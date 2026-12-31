//! Making a backup and restoring one (APP001, APP002; `design/backup-format.md`). A restore
//! gets a file that [`super::check`] accepted, and replaces everything or nothing. Not in
//! the file, and kept: password, sessions, failed logins, devices, keys and the time zone.

use std::collections::BTreeSet;

use super::{
    check::{Checked, CheckedRule, CheckedTask},
    format::{FORMAT, VERSION},
    instant, v1,
};
use crate::{
    clock::DAY,
    storage::Write,
    tasks::{
        actions::{Action, Trigger},
        book::{
            Book, Moment, new_handle,
            records::{
                CustomView, DELETED_TASKS, EVENT_TEMPLATES, EVENTS, Event, EventTemplate,
                NOTIFICATIONS, Repeat, SETTINGS, SETTINGS_ID, TAGS, TASK_TEMPLATES, TASKS, Tag,
                Task, TaskTemplate, Timer, VIEWS,
            },
        },
        error::TaskError,
        phases::Phase,
        recurrence::{RecurSpec, Rule, Weekdays},
        timezone::FALLBACK_ZONE,
        validation::CalDate,
    },
};

/// A made backup and what the response needs to name it.
pub struct Exported {
    /// The file content (JSON).
    pub json: Vec<u8>,
    /// Today's date in the owner's zone, `YYYY-MM-DD`, for the file name.
    pub file_date: String,
    /// Number of tasks, for the log.
    pub tasks: usize,
}

/// How many records of each kind a restore replaced or inserted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    /// Tasks, active and completed.
    pub tasks: usize,
    /// Tags.
    pub tags: usize,
    /// Custom views.
    pub views: usize,
    /// Events.
    pub events: usize,
}

impl Counts {
    /// The counts of what a checked backup holds.
    pub fn of(checked: &Checked) -> Self {
        Self {
            tasks: checked.tasks.len(),
            tags: checked.tags.len(),
            views: checked.views.len(),
            events: checked.events.len(),
        }
    }
}

/// Makes the backup file. The day in its name is that of `now`.
pub fn export(book: &Book, now: Moment<'_>) -> Result<Exported, TaskError> {
    let backup = backup(book, now.at);
    let json = serde_json::to_vec_pretty(&backup)
        .map_err(|e| TaskError::Internal(format!("backup serialisation: {e}")))?;
    Ok(Exported {
        json,
        file_date: now.today().to_string(),
        tasks: backup.tasks.len(),
    })
}

/// `rows` as records of the file, the oldest first.
fn oldest_first<'a, R: 'a, T>(
    rows: impl Iterator<Item = (&'a str, &'a R)>,
    created_at: impl Fn(&R) -> i64,
    record: impl Fn(&str, &R) -> T,
) -> Vec<T> {
    let mut rows: Vec<(&str, &R)> = rows.collect();
    rows.sort_by_key(|(id, row)| (created_at(row), *id));
    rows.into_iter().map(|(id, row)| record(id, row)).collect()
}

/// `ids` in order.
fn sorted(mut ids: Vec<String>) -> Vec<String> {
    ids.sort();
    ids
}

/// The word of a phase in the file: [`Phase::Before`] is left out.
fn phase_word(phase: Phase) -> Option<String> {
    (phase != Phase::Before).then(|| phase.as_str().to_owned())
}

/// The content of the file. Only what is named here gets in, so no secret can.
fn backup(book: &Book, now: i64) -> v1::Backup {
    let text = |day: Option<CalDate>| day.map(|day| day.to_string());
    let tag = |id: &str, tag: &Tag| v1::Tag {
        id: Some(id.to_owned()),
        name: Some(tag.name.clone()),
        created_at: Some(instant::text(tag.created_at)),
        pinned_at: tag.pinned_at.map(instant::text),
    };
    let view = |id: &str, view: &CustomView| v1::View {
        id: Some(id.to_owned()),
        name: Some(view.name.clone()),
        match_mode: Some(view.mode.as_str().to_owned()),
        start_from: text(view.start.from),
        start_to: text(view.start.to),
        due_from: text(view.due.from),
        due_to: text(view.due.to),
        window_basis: view.window.map(|(basis, _)| basis.as_str().to_owned()),
        window_days: view.window.map(|(_, days)| days.into()),
        tags: sorted(view.tags.clone()),
        created_at: Some(instant::text(view.created_at)),
        pinned_at: view.pinned_at.map(instant::text),
    };
    let event = |id: &str, event: &Event| v1::Event {
        id: Some(id.to_owned()),
        name: Some(event.name.clone()),
        start_date: Some(event.start.to_string()),
        end_date: Some(event.end.to_string()),
        tags: sorted(event.tags.clone()),
        pauses: sorted(book.repeating(&event.paused)),
        phases: phases(book, id),
        created_at: Some(instant::text(event.created_at)),
        pinned_at: event.pinned_at.map(instant::text),
    };
    let event_template = |id: &str, template: &EventTemplate| v1::EventTemplate {
        id: Some(id.to_owned()),
        name: Some(template.name.clone()),
        length_days: template.length.map(i64::from),
        tags: sorted(template.tags.clone()),
        pauses: sorted(book.repeating(&template.paused)),
        tasks: template
            .lines
            .iter()
            .map(|line| v1::TemplateTask {
                text: Some(line.text.clone()),
                days_before: line.days_before.map(i64::from),
                phase: phase_word(line.phase),
                subtask: line.subtask.then_some(true),
            })
            .collect(),
        created_at: Some(instant::text(template.created_at)),
    };
    let zone = book.settings().time_zone;
    v1::Backup {
        format: FORMAT.to_owned(),
        version: VERSION,
        exported_at: Some(instant::text(now)),
        app_version: Some(env!("CARGO_PKG_VERSION").to_owned()),
        time_zone: Some(zone.unwrap_or_else(|| FALLBACK_ZONE.to_owned())),
        tags: oldest_first(book.tags.iter(), |tag| tag.created_at, tag),
        tasks: oldest_first(book.tasks.iter(), |task| task.created_at, task_record),
        views: oldest_first(book.views.iter(), |view| view.created_at, view),
        events: oldest_first(book.events.iter(), |event| event.created_at, event),
        task_templates: oldest_first(
            book.task_templates.iter(),
            |template| template.created_at,
            task_template_record,
        ),
        event_templates: oldest_first(
            book.event_templates.iter(),
            |template| template.created_at,
            event_template,
        ),
    }
}

/// The phases of the tasks in the event `event`, the oldest task first.
fn phases(book: &Book, event: &str) -> Vec<v1::EventPhase> {
    let tasks = book.tasks.iter();
    let tasks = tasks.filter(|(_, task)| task.phases.contains_key(event));
    let phase = |id: &str, task: &Task| v1::EventPhase {
        task: Some(id.to_owned()),
        phase: task.phases.get(event).copied().and_then(phase_word),
    };
    oldest_first(tasks, |task| task.created_at, phase)
}

/// The weekdays of a rule as numbers, Monday is 1.
fn weekdays(spec: &RecurSpec) -> Vec<i64> {
    let set = spec.weekday.as_deref().and_then(Weekdays::parse);
    set.map(|set| set.days().map(i64::from).collect())
        .unwrap_or_default()
}

/// A task as a record of the file.
fn task_record(id: &str, task: &Task) -> v1::Task {
    let text = |day: Option<CalDate>| day.map(|day| day.to_string());
    let action = |trigger: Trigger, action: &Action| v1::TaskAction {
        trigger: Some(trigger.as_str().to_owned()),
        kind: Some(action.kind.as_str().to_owned()),
        text: Some(action.text.clone()).filter(|text| !text.is_empty()),
        days: action.days.map(i64::from),
    };
    let completed = task.actions.iter().map(|a| action(Trigger::Completed, a));
    let ended = task.timer_actions.iter();
    let ended = ended.map(|a| action(Trigger::TimerEnded, a));
    v1::Task {
        id: Some(id.to_owned()),
        title: Some(task.title.clone()),
        description: task.description.clone(),
        due_date: text(task.due),
        start_date: text(task.start),
        remind_at: task.remind_at.map(|time| time.to_string()),
        created_at: Some(instant::text(task.created_at)),
        position: task.position.map(instant::text),
        completed_at: task.completed_at.map(instant::text),
        last_completed_at: task.last_completed_at.map(instant::text),
        tags: sorted(task.tags.clone()),
        recurrence: task.repeat.as_ref().map(repeat_record),
        parent: task.parent.clone(),
        actions: completed.chain(ended).collect(),
        timer_minutes: task.timer.as_ref().map(|timer| timer.minutes.into()),
        title_before: task.original_title.clone(),
    }
}

/// A repeat rule as a record of the file.
fn repeat_record(repeat: &Repeat) -> v1::Recurrence {
    let text = |day: Option<CalDate>| day.map(|day| day.to_string());
    let spec = repeat.rule.to_spec();
    let days = weekdays(&spec);
    v1::Recurrence {
        kind: Some(spec.kind),
        n: spec.n.map(i64::from),
        unit: spec.unit,
        // The first weekday, and the whole list only when there are more.
        weekday: days.first().copied(),
        weekdays: if days.len() > 1 { days } else { Vec::new() },
        month: spec.month.map(i64::from),
        day: spec.day.map(i64::from),
        anchor: Some(repeat.anchor.to_string()),
        active: Some(repeat.active),
        prev_due_date: text(repeat.previous_due),
        prev_start_date: text(repeat.previous_start),
        unpaused_due_date: text(repeat.unpaused_due),
        moved_due_date: text(repeat.moved_due),
        until: text(repeat.until),
    }
}

/// A task template as a record of the file.
fn task_template_record(id: &str, template: &TaskTemplate) -> v1::TaskTemplate {
    let recurrence = |rule: Rule| {
        let spec = rule.to_spec();
        v1::TemplateRecurrence {
            weekdays: weekdays(&spec),
            kind: Some(spec.kind),
            n: spec.n.map(i64::from),
            unit: spec.unit,
            month: spec.month.map(i64::from),
            day: spec.day.map(i64::from),
        }
    };
    v1::TaskTemplate {
        id: Some(id.to_owned()),
        text: Some(template.text.clone()),
        description: template.description.clone(),
        due_offset: template.due.map(i64::from),
        start_offset: template.start.map(i64::from),
        remind_at: template.remind_at.map(|time| time.to_string()),
        recurrence: template.rule.map(recurrence),
        subtasks: template.subtasks.clone(),
        created_at: Some(instant::text(template.created_at)),
    }
}

/// The times of creation of one kind of record: those of the file, or now. Each is used once,
/// so that records keep the order they have in the file.
struct CreationTimes {
    /// Used for a record without a time.
    now: i64,
    /// The times given out.
    taken: BTreeSet<i64>,
}

impl CreationTimes {
    /// For a new kind of record.
    fn new(now: i64) -> Self {
        let taken = BTreeSet::new();
        Self { now, taken }
    }

    /// The time for the next record.
    fn next(&mut self, created_at: Option<&String>) -> i64 {
        let mut at = time(created_at).unwrap_or(self.now);
        while !self.taken.insert(at) {
            at += 1;
        }
        at
    }
}

/// A checked instant of the file.
fn time(text: Option<&String>) -> Option<i64> {
    text.and_then(|text| instant::parse_exact(text))
}

/// Replaces all tasks, tags, views, events and templates with those of a checked file, and
/// forgets the deleted tasks and waiting notifications. The password, logins, push
/// subscriptions and settings stay, but no completed task is removed for a day. The old
/// records are not read, except the settings, so this also helps when one is damaged.
/// Reminders that have passed are not sent. Returns the counts before and after.
pub fn restore(
    tx: &mut impl Write,
    checked: &Checked,
    now: Moment<'_>,
) -> Result<(Counts, Counts), TaskError> {
    let before = Counts {
        tasks: tx.clear(&TASKS)?,
        tags: tx.clear(&TAGS)?,
        views: tx.clear(&VIEWS)?,
        events: tx.clear(&EVENTS)?,
    };
    tx.clear(&TASK_TEMPLATES)?;
    tx.clear(&EVENT_TEMPLATES)?;
    tx.clear(&DELETED_TASKS)?;
    tx.clear(&NOTIFICATIONS)?;
    let mut book = Book::empty();
    insert_tags(&mut book, checked, now.at)?;
    insert_tasks(&mut book, checked, now);
    insert_views_and_events(&mut book, checked, now.at);
    insert_templates(&mut book, checked, now.at);
    book.save(tx)?;
    // The file doesn't say whether completed tasks were to be kept: leave time to choose
    // that before the old ones in it are removed for good (TK016).
    let mut settings = tx.get(&SETTINGS, SETTINGS_ID)?.unwrap_or_default();
    settings.cleanup_after = settings.cleanup_after.max(Some(now.at + DAY));
    tx.put(&SETTINGS, SETTINGS_ID, &settings)?;
    Ok((before, Counts::of(checked)))
}

/// Adds the tags, and the parents that the file doesn't have.
fn insert_tags(book: &mut Book, checked: &Checked, now: i64) -> Result<(), TaskError> {
    let mut times = CreationTimes::new(now);
    for item in &checked.tags {
        let tag = Tag {
            name: item.name.clone(),
            created_at: times.next(item.created_at.as_ref()),
            pinned_at: time(item.pinned_at.as_ref()),
        };
        book.tags.insert(&item.id, tag);
    }
    let names: Vec<&str> = checked.tags.iter().map(|tag| tag.name.as_str()).collect();
    for name in book.missing_tags(&names) {
        let tag = Tag {
            name: name.to_owned(),
            created_at: times.next(None),
            pinned_at: None,
        };
        book.tags.insert(&new_handle("tag", name)?, tag);
    }
    Ok(())
}

/// Adds the tasks, with their phases in the events.
fn insert_tasks(book: &mut Book, checked: &Checked, now: Moment<'_>) {
    let mut times = CreationTimes::new(now.at);
    for item in &checked.tasks {
        let mut task = task_of(item, times.next(item.created_at.as_ref()));
        task.skip_passed_reminder(now);
        book.tasks.insert(&item.id, task);
    }
    for event in &checked.events {
        for (task, phase) in &event.phases {
            if let Some(task) = book.tasks.get_mut(task) {
                task.phases.insert(event.id.clone(), *phase);
            }
        }
    }
}

/// The task of a checked record.
fn task_of(item: &CheckedTask, created_at: i64) -> Task {
    let repeat = |rule: CheckedRule| Repeat {
        active: rule.active,
        previous_due: rule.prev_due,
        previous_start: rule.prev_start,
        unpaused_due: rule.moved.map(|(unpaused, _)| unpaused),
        moved_due: rule.moved.map(|(_, moved)| moved),
        ..Repeat::new(rule.rule, rule.until, rule.anchor)
    };
    Task {
        title: item.title.clone(),
        description: item.description.clone(),
        due: item.due,
        start: item.start,
        remind_at: item.remind,
        created_at,
        position: time(item.position.as_ref()),
        completed_at: time(item.completed_at.as_ref()),
        last_completed_at: time(item.last_completed_at.as_ref()),
        parent: item.parent.clone(),
        tags: sorted(item.tags.clone()),
        repeat: item.recurrence.map(repeat),
        actions: item.actions.clone(),
        timer_actions: item.timer_actions.clone(),
        timer: item.timer_minutes.map(Timer::stopped),
        original_title: item.title_before.clone(),
        ..Task::default()
    }
}

/// Adds the custom views and the events.
fn insert_views_and_events(book: &mut Book, checked: &Checked, now: i64) {
    let mut times = CreationTimes::new(now);
    for item in &checked.views {
        let view = CustomView {
            name: item.view.name.clone(),
            mode: item.view.mode,
            start: item.view.start,
            due: item.view.due,
            window: item.view.window,
            tags: sorted(item.view.tags.clone()),
            created_at: times.next(item.created_at.as_ref()),
            pinned_at: time(item.pinned_at.as_ref()),
        };
        book.views.insert(&item.id, view);
    }
    let mut times = CreationTimes::new(now);
    for item in &checked.events {
        let event = Event {
            name: item.event.name.clone(),
            start: item.event.start,
            end: item.event.end,
            tags: sorted(item.event.tags.clone()),
            paused: sorted(item.event.pauses.clone()),
            created_at: times.next(item.created_at.as_ref()),
            pinned_at: time(item.pinned_at.as_ref()),
        };
        book.events.insert(&item.id, event);
    }
}

/// Adds the task and event templates.
fn insert_templates(book: &mut Book, checked: &Checked, now: i64) {
    let mut times = CreationTimes::new(now);
    for item in &checked.task_templates {
        let new = &item.template;
        let template = TaskTemplate {
            text: new.text.clone(),
            description: new.description.clone(),
            due: new.due,
            start: new.start,
            remind_at: new.remind,
            rule: new.rule,
            subtasks: new.subtasks.clone(),
            created_at: times.next(item.created_at.as_ref()),
        };
        book.task_templates.insert(&item.id, template);
    }
    let mut times = CreationTimes::new(now);
    for item in &checked.event_templates {
        let new = &item.template;
        let template = EventTemplate {
            name: new.name.clone(),
            length: new.length,
            tags: sorted(new.tags.clone()),
            paused: sorted(new.pauses.clone()),
            lines: new.tasks.clone(),
            created_at: times.next(item.created_at.as_ref()),
        };
        book.event_templates.insert(&item.id, template);
    }
}
