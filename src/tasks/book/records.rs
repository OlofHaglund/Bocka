//! The stored records of tasks, tags, views and events. Table and field names are part of
//! the stored data: never change them, only add optional fields.
//!
//! A record is kept under its handle, the random UUID the browser knows it by. What belongs
//! to one record is a field of it (a task's tags, an event's paused tasks). Times are those
//! of [`crate::clock`].

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error};

use super::super::{
    custom_views::{DateRange, MatchMode, WindowBasis},
    phases::Phase,
    recurrence::{RecurSpec, Rule},
    tags::name_key,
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
}

impl Task {
    /// The repeat rule, unless it has ended.
    pub fn active_repeat(&self) -> Option<&Repeat> {
        self.repeat.as_ref().filter(|repeat| repeat.active)
    }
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

/// Stores a type as the word it already has, and refuses any other when reading.
macro_rules! stored_as_word {
    ($type:ty, $word:expr, $parse:expr) => {
        impl Serialize for $type {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                let word: fn(&$type) -> String = $word;
                serializer.serialize_str(&word(self))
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
