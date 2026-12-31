//! The stored records of tasks, tags, views and events. Table and field names are part of
//! the stored data: never change them, only add optional fields.
//!
//! A record is kept under its handle, the random UUID the browser knows it by. What belongs
//! to one record is a field of it (a task's tags, an event's paused tasks). Times are those
//! of [`crate::clock`].

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error};

use super::super::{
    actions::{Action, ActionKind},
    custom_views::{DateRange, MatchMode, WindowBasis},
    phases::Phase,
    recurrence::{RecurSpec, Rule},
    tags::name_key,
    templates::TemplateLine,
    validation::{CalDate, RemindAt, parse_date, parse_remind_at},
};
use crate::storage::Table;

/// The tasks.
pub const TASKS: Table<Task> = Table::new("tasks");
/// The tags.
pub const TAGS: Table<Tag> = Table::new("tags");
/// The custom views.
pub const VIEWS: Table<CustomView> = Table::new("views");
/// The events.
pub const EVENTS: Table<Event> = Table::new("events");
/// The task templates.
pub const TASK_TEMPLATES: Table<TaskTemplate> = Table::new("task_templates");
/// The event templates.
pub const EVENT_TEMPLATES: Table<EventTemplate> = Table::new("event_templates");
/// Deleted tasks that can still be brought back.
pub const DELETED_TASKS: Table<DeletedTask> = Table::new("deleted_tasks");
/// Notifications of actions that wait to be sent.
pub const NOTIFICATIONS: Table<Notification> = Table::new("notifications");
/// The settings.
pub const SETTINGS: Table<Settings> = Table::new("settings");
/// The handle of the only record of the settings.
pub(crate) const SETTINGS_ID: &str = "settings";

/// A task.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Task {
    /// The title without its tags.
    pub title: String,
    /// The description, never empty.
    pub description: Option<String>,
    /// The due date.
    pub due: Option<CalDate>,
    /// The start date, not after the due date.
    pub start: Option<CalDate>,
    /// The time of the reminder on the due date.
    pub remind_at: Option<RemindAt>,
    /// The due date whose reminder was handled.
    pub reminded_for: Option<CalDate>,
    /// When it was created.
    pub created_at: i64,
    /// Its place in the lists when the owner moved it (TK017): on the same scale as
    /// `created_at`, which counts without it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub position: Option<i64>,
    /// When it was checked; `None` while it is active.
    pub completed_at: Option<i64>,
    /// When a repeating task was last checked.
    pub last_completed_at: Option<i64>,
    /// The handle of the parent of a subtask.
    pub parent: Option<String>,
    /// The handles of its tags.
    pub tags: Vec<String>,
    /// The repeat rule.
    pub repeat: Option<Repeat>,
    /// Its phase per event handle; no entry is [`Phase::Before`].
    pub phases: BTreeMap<String, Phase>,
    /// What happens when it is checked, in order.
    pub actions: Vec<Action>,
    /// What happens when the time of its timer is up, in order.
    pub timer_actions: Vec<Action>,
    /// Its latest timer.
    pub timer: Option<Timer>,
    /// The title that comes back at the next occurrence, when an action changed it.
    pub original_title: Option<String>,
    /// The title change that an uncheck undoes.
    pub title_change: Option<TitleChange>,
    /// The check whose uncheck removes this task again.
    pub created_by: Option<CreatedBy>,
}

impl Task {
    /// What the lists are sorted by (TK017): views with the highest first, the subtasks of a
    /// parent with the lowest first.
    pub fn order(&self) -> i64 {
        self.position.unwrap_or(self.created_at)
    }

    /// The repeat rule, unless it has ended.
    pub fn active_repeat(&self) -> Option<&Repeat> {
        self.repeat.as_ref().filter(|repeat| repeat.active)
    }

    /// The task without what only matters while it is in use: a handled reminder, a running
    /// timer (its length stays) and what the latest check did. This is what a deleted task
    /// comes back with, and what is compared to see if the owner changed a task.
    pub fn at_rest(&self) -> Self {
        Self {
            reminded_for: None,
            timer: self
                .timer
                .as_ref()
                .map(|timer| Timer::stopped(timer.minutes)),
            title_change: None,
            created_by: None,
            ..self.clone()
        }
    }
}

/// A task template. Its dates are days after the day it is used.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskTemplate {
    /// The title with its `#tag` words.
    pub text: String,
    /// The description, never empty.
    pub description: Option<String>,
    /// The due date.
    pub due: Option<i32>,
    /// The start date, not after the due date.
    pub start: Option<i32>,
    /// The time of the reminder.
    pub remind_at: Option<RemindAt>,
    /// The repeat rule.
    pub rule: Option<Rule>,
    /// The titles of its subtasks with their `#tag` words.
    pub subtasks: Vec<String>,
    /// When it was created.
    pub created_at: i64,
}

/// An event template.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventTemplate {
    /// The name.
    pub name: String,
    /// Days from the first to the last, both included; `None` when it differs.
    pub length: Option<i32>,
    /// The handles of its tags.
    pub tags: Vec<String>,
    /// The handles of the repeating tasks it pauses.
    pub paused: Vec<String>,
    /// The tasks it creates.
    pub lines: Vec<TemplateLine>,
    /// When it was created.
    pub created_at: i64,
}

/// The latest timer of a task: running, ended or stopped.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Timer {
    /// The length in minutes.
    pub minutes: i32,
    /// When the time is up, while it runs.
    pub ends_at: Option<i64>,
    /// When the time was up, until the owner stops it or checks the task.
    pub ended_at: Option<i64>,
    /// The error code when its actions were refused.
    pub failed: Option<String>,
}

impl Timer {
    /// A timer that doesn't run.
    pub fn stopped(minutes: i32) -> Self {
        Self {
            minutes,
            ends_at: None,
            ended_at: None,
            failed: None,
        }
    }
}

/// How a check changed the title of a task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TitleChange {
    /// The title before.
    pub before: String,
    /// [`Task::original_title`] before.
    pub original_before: Option<String>,
    /// The title after.
    pub after: String,
    /// The handle of the task whose uncheck undoes it.
    pub undone_with: String,
}

/// The check that created a task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreatedBy {
    /// The handle of the task whose uncheck removes it.
    pub undone_with: String,
    /// The task as it was created ([`Task::at_rest`]): once changed, it stays.
    pub as_created: Box<Task>,
}

/// A deleted task, for the undo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeletedTask {
    /// When it was deleted.
    pub deleted_at: i64,
    /// The task and then its subtasks, with their handles.
    pub tasks: Vec<(String, Task)>,
    /// Their tags and the parents of those, with their handles.
    pub tags: Vec<(String, Tag)>,
    /// The handles of the events that paused it.
    pub paused_by: Vec<String>,
    /// The handles of the event templates that paused it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paused_by_templates: Vec<String>,
}

/// A notification that waits to be sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notification {
    /// The title of the task.
    pub title: String,
    /// The text below it.
    pub body: String,
    /// When the action ran.
    pub created_at: i64,
}

/// The settings.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// The name of the time zone the owner was in last; `None` is UTC.
    pub time_zone: Option<String>,
    /// Completed tasks are never removed; otherwise after a month.
    pub keep_completed: bool,
    /// No completed task is removed before this time.
    pub cleanup_after: Option<i64>,
}

/// The repeat rule of a task with its bookkeeping.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Repeat {
    /// The rule.
    pub rule: Rule,
    /// The last day the task may be due; `None` repeats forever.
    pub until: Option<CalDate>,
    /// The due date when the rule was set.
    pub anchor: CalDate,
    /// False once the rule has ended.
    pub active: bool,
    /// The due date before the latest check, for its undo.
    pub previous_due: Option<CalDate>,
    /// The start date before the latest check.
    pub previous_start: Option<CalDate>,
    /// The due date before an event moved the task.
    pub unpaused_due: Option<CalDate>,
    /// The due date the event moved it to.
    pub moved_due: Option<CalDate>,
}

impl Repeat {
    /// A fresh rule that starts at the due date `anchor`.
    pub fn new(rule: Rule, until: Option<CalDate>, anchor: CalDate) -> Self {
        Self {
            rule,
            until,
            anchor,
            active: true,
            previous_due: None,
            previous_start: None,
            unpaused_due: None,
            moved_due: None,
        }
    }

    /// Remembers that the task would be due on `unpaused` if no event paused it, while it is
    /// due on `moved`. The same date twice forgets it: nothing was moved.
    pub fn remember_move(&mut self, unpaused: CalDate, moved: CalDate) {
        let is_moved = unpaused != moved;
        self.unpaused_due = is_moved.then_some(unpaused);
        self.moved_due = is_moved.then_some(moved);
    }
}

/// A tag. Its parent is the tag whose name is the part before the last `/`, which always
/// exists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tag {
    /// The name as first spelled, with its parents (`home/garden`).
    pub name: String,
    /// When it was created.
    pub created_at: i64,
    /// When it was pinned.
    pub pinned_at: Option<i64>,
}

impl Tag {
    /// What it is found and sorted by; no two tags have the same.
    pub fn key(&self) -> String {
        name_key(&self.name)
    }
}

/// A custom view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomView {
    /// The name.
    pub name: String,
    /// How its conditions combine.
    pub mode: MatchMode,
    /// The start dates it shows.
    pub start: DateRange,
    /// The due dates it shows.
    pub due: DateRange,
    /// The coming days it shows: by which date, and how many (1 to 365).
    pub window: Option<(WindowBasis, i32)>,
    /// The handles of its tags.
    pub tags: Vec<String>,
    /// When it was created.
    pub created_at: i64,
    /// When it was pinned.
    pub pinned_at: Option<i64>,
}

/// An event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    /// The name.
    pub name: String,
    /// The first day.
    pub start: CalDate,
    /// The last day, not before the first.
    pub end: CalDate,
    /// The handles of its tags.
    pub tags: Vec<String>,
    /// The handles of the repeating tasks it pauses.
    pub paused: Vec<String>,
    /// When it was created.
    pub created_at: i64,
    /// When it was pinned.
    pub pinned_at: Option<i64>,
}

/// Stores a type as the word it already has, and refuses any other when reading. A value that
/// could not be read again is refused when saving: one such record would make all unreadable.
macro_rules! stored_as_word {
    ($type:ty, $word:expr, $parse:expr) => {
        impl Serialize for $type {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                let word: fn(&$type) -> String = $word;
                let parse: fn(&str) -> Option<$type> = $parse;
                let word = word(self);
                if parse(&word).as_ref() != Some(self) {
                    return Err(serde::ser::Error::custom("unknown value"));
                }
                serializer.serialize_str(&word)
            }
        }

        impl<'de> Deserialize<'de> for $type {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let parse: fn(&str) -> Option<$type> = $parse;
                parse(&String::deserialize(deserializer)?)
                    .ok_or_else(|| D::Error::custom("unknown value"))
            }
        }
    };
}

stored_as_word!(CalDate, ToString::to_string, |word| parse_date(word)
    .ok()
    .flatten()
    .filter(|day| day.to_string() == word));
stored_as_word!(RemindAt, ToString::to_string, |word| parse_remind_at(word)
    .ok()
    .flatten());
stored_as_word!(Phase, |phase| phase.as_str().to_owned(), Phase::parse);
stored_as_word!(MatchMode, |mode| mode.as_str().to_owned(), |word| {
    [Self::All, Self::Any]
        .into_iter()
        .find(|mode| mode.as_str() == word)
});
stored_as_word!(WindowBasis, |basis| basis.as_str().to_owned(), |word| {
    [Self::Due, Self::Start]
        .into_iter()
        .find(|basis| basis.as_str() == word)
});

stored_as_word!(
    ActionKind,
    |kind| kind.as_str().to_owned(),
    ActionKind::parse
);

/// Stored as its [`RecurSpec`], the form the browser gets too.
impl Serialize for Rule {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.to_spec().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Rule {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Rule::from_spec(&RecurSpec::deserialize(deserializer)?)
            .ok_or_else(|| D::Error::custom("unknown repeat rule"))
    }
}
