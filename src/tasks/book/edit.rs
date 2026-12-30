//! The detail view of a task and everything it saves (TK004, TK005, TK012, EV001), and
//! delaying a task (TK011). Text is never logged, only its length.

use super::{
    super::{
        actions::{Action, ActionError, TaskAction, Trigger, parse_actions},
        api::{SubtaskItem, TaskDetail, TaskEvent},
        delay::{DelayError, TOMORROW, delayed_start},
        error::TaskError,
        phases::Phase,
        recurrence::{RecurFields, RecurSpec, add_days, parse_recurrence, parse_until},
        subtasks::check_rule,
        tags::parse_title,
        validation::{
            DateError, parse_date, parse_handle, validate_dates, validate_description,
            validate_remind,
        },
    },
    Book, Moment,
    records::{Event, Repeat, Task},
};

impl Book {
    /// Everything the detail view shows about the task named by a handle from a request.
    pub fn get_detail(&self, handle: &str) -> Result<TaskDetail, TaskError> {
        self.detail(&self.find_task(handle)?)
    }

    /// Everything the detail view shows about the task `id`.
    pub(super) fn detail(&self, id: &str) -> Result<TaskDetail, TaskError> {
        let task = self.tasks.get(id).ok_or(TaskError::Gone)?;
        let actions = |actions: &[Action]| {
            let action = |action: &Action| TaskAction {
                kind: action.kind.as_str().to_owned(),
                text: action.text.clone(),
                days: action.days,
            };
            actions.iter().map(action).collect()
        };
        let subtask = |(id, task): (&str, &Task)| SubtaskItem {
            id: id.to_owned(),
            title: task.title.clone(),
            completed: task.completed_at.is_some(),
            tags: self.tags_of_task(id),
        };
        let spec = |repeat: &Repeat| RecurSpec::new(repeat.rule, repeat.until);
        Ok(TaskDetail {
            id: id.to_owned(),
            title: task.title.clone(),
            description: task.description.clone(),
            due_date: task.due.map(|day| day.to_string()),
            start_date: task.start.map(|day| day.to_string()),
            remind_at: task.remind_at.map(|time| time.to_string()),
            tags: self.tags_of_task(id),
            completed: task.completed_at.is_some(),
            recurrence: task.active_repeat().map(spec),
            events: self.events_of_task(task),
            parent: task.parent.as_deref().and_then(|id| self.task_ref(id)),
            subtasks: self.subtasks_of(id).into_iter().map(subtask).collect(),
            actions: actions(&task.actions),
            timer_actions: actions(&task.timer_actions),
            timer_minutes: task.timer.as_ref().map(|timer| timer.minutes),
        })
    }

    /// The events the task is part of, oldest first, with its phase in each.
    fn events_of_task(&self, task: &Task) -> Vec<TaskEvent> {
        let mut events: Vec<(&str, &Event)> = self
            .events
            .iter()
            .filter(|(_, event)| self.is_in_event(task, event))
            .collect();
        events.sort_by_key(|(_, event)| event.created_at);
        let link = |(id, event): (&str, &Event)| TaskEvent {
            id: id.to_owned(),
            name: event.name.clone(),
            phase: {
                let phase = task.phases.get(id).copied().unwrap_or_default();
                phase.as_str().to_owned()
            },
        };
        events.into_iter().map(link).collect()
    }

    /// Saves a new title. Its `#tag` words are added to the tags of the task. A title the
    /// owner changes is kept: one that an action replaced no longer comes back (TK014).
    pub fn update_title(
        &mut self,
        handle: &str,
        raw_title: &str,
        now: i64,
    ) -> Result<TaskDetail, TaskError> {
        let parsed = parse_title(raw_title)?;
        let id = self.find_task(handle)?;
        self.add_tags(&id, &[], &parsed.tags, now)?;
        let task = self.tasks.get_mut(&id).ok_or(TaskError::Gone)?;
        if task.title != parsed.title {
            task.original_title = None;
        }
        leptos::logging::log!("task title saved: length={}", parsed.title.chars().count());
        task.title = parsed.title;
        self.detail(&id)
    }

    /// Saves a new description; an empty one removes it.
    pub fn update_description(
        &mut self,
        handle: &str,
        raw_description: &str,
    ) -> Result<TaskDetail, TaskError> {
        let description = validate_description(raw_description)?;
        let id = self.find_task(handle)?;
        let length = description.as_ref().map_or(0, |text| text.chars().count());
        leptos::logging::log!("task description saved: length={length}");
        self.tasks.get_mut(&id).ok_or(TaskError::Gone)?.description = description;
        self.detail(&id)
    }

    /// Saves both dates, the repeat rule and the reminder together; an empty value removes
    /// what it stands for. A new rule, or other dates, start the rule afresh from the due
    /// date; another last day alone doesn't. A changed due date or reminder time makes the
    /// reminder due again.
    pub fn update_dates(
        &mut self,
        handle: &str,
        raw_due: &str,
        raw_start: &str,
        raw_recur: &RecurFields<'_>,
        raw_remind: &str,
    ) -> Result<TaskDetail, TaskError> {
        let rejected = |e: &TaskError| {
            leptos::logging::warn!("dates rejected: code={}", e.code());
        };
        let (due, start) = validate_dates(raw_due, raw_start)?;
        let (rule, until) = parse_recurrence(raw_recur, due)
            .and_then(|rule| Ok((rule, parse_until(raw_recur)?)))
            .map_err(TaskError::from)
            .inspect_err(rejected)?;
        let remind_at = validate_remind(raw_remind, due)
            .map_err(TaskError::from)
            .inspect_err(rejected)?;
        let id = self.find_task(handle)?;
        let task = self.tasks.get_mut(&id).ok_or(TaskError::Gone)?;
        check_rule(task.parent.is_some(), rule.is_some())
            .map_err(TaskError::from)
            .inspect_err(rejected)?;
        if (task.due, task.remind_at) != (due, remind_at) {
            task.reminded_for = None;
        }
        let old_rule = task.active_repeat().map(|repeat| repeat.rule);
        let is_same = (task.due, task.start, old_rule) == (due, start, rule);
        (task.due, task.start, task.remind_at) = (due, start, remind_at);
        if is_same {
            if let Some(repeat) = task.repeat.as_mut().filter(|repeat| repeat.active) {
                repeat.until = until;
            }
        } else {
            task.last_completed_at = None;
            task.repeat = rule
                .zip(due)
                .map(|(rule, due)| Repeat::new(rule, until, due));
            if task.repeat.is_none() {
                self.forget_original_titles(&id);
            }
        }
        self.detail(&id)
    }

    /// Replaces the actions of a task for `trigger`; the format is that of
    /// [`parse_actions`].
    pub fn save_actions(
        &mut self,
        handle: &str,
        trigger: &str,
        raw: &str,
    ) -> Result<TaskDetail, TaskError> {
        let parsed = Trigger::parse(trigger)
            .ok_or_else(|| ActionError::Invalid.into())
            .and_then(|trigger| Ok((trigger, parse_actions(raw)?)));
        let (trigger, actions) = parsed.inspect_err(|e: &TaskError| {
            leptos::logging::warn!("actions rejected: code={}", e.code());
        })?;
        let id = self.find_task(handle)?;
        let task = self.tasks.get_mut(&id).ok_or(TaskError::Gone)?;
        leptos::logging::log!("task actions saved: count={}", actions.len());
        match trigger {
            Trigger::Completed => task.actions = actions,
            Trigger::TimerEnded => task.timer_actions = actions,
        }
        self.detail(&id)
    }

    /// Sets the phase of a task in an event it is part of.
    pub fn set_phase(
        &mut self,
        task: &str,
        event: &str,
        phase: &str,
    ) -> Result<TaskDetail, TaskError> {
        let Some(phase) = Phase::parse(phase) else {
            leptos::logging::warn!("phase rejected: code=event_phase length={}", phase.len());
            return Err(TaskError::EventPhase);
        };
        let id = self.find_task(task)?;
        let event = parse_handle(event).filter(|event| self.events.get(event).is_some());
        let Some(event) = event else {
            leptos::logging::warn!("event gone");
            return Err(TaskError::EventGone);
        };
        if !self.set_phase_if_member(&id, &event, phase) {
            leptos::logging::warn!("phase rejected: code=event_not_member");
            return Err(TaskError::EventNotMember);
        }
        leptos::logging::log!("task phase saved: phase={}", phase.as_str());
        self.detail(&id)
    }

    /// Moves an open task to a later due date (`YYYY-MM-DD` or [`TOMORROW`]), its start date
    /// with it, and returns the new date. The repeat rule keeps its anchor, so a repeating
    /// task goes on as planned afterwards; the reminder is due again.
    pub fn delay_task(
        &mut self,
        handle: &str,
        raw_to: &str,
        now: Moment<'_>,
    ) -> Result<String, TaskError> {
        let chosen = match raw_to {
            TOMORROW => None,
            raw => Some(parse_date(raw)?.ok_or(DateError::Invalid)?),
        };
        let id = self.find_task(handle)?;
        let task = self.tasks.get_mut(&id).ok_or(TaskError::Gone)?;
        if task.completed_at.is_some() {
            return Err(DelayError::Done.into());
        }
        let today = now.today();
        let to = chosen
            .or_else(|| add_days(today, 1))
            .ok_or(DateError::Range)?;
        task.start = delayed_start(task.due, task.start, to, today).inspect_err(|e| {
            leptos::logging::warn!("delay rejected: code={}", e.code());
        })?;
        task.due = Some(to);
        task.reminded_for = None;
        leptos::logging::log!("task delayed");
        Ok(to.to_string())
    }
}
