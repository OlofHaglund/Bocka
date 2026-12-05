//! Input rules for events (EV001, `design/events.md`): name, period, tags and the
//! tasks to pause. Pure functions, no database. The name rules are those of a view
//! name (events and custom views share one name space).

use super::{
    custom_views::{ViewError, parse_tag_handles, validate_name},
    error::TaskError,
    tags::name_key,
    validation::{CalDate, DateError, parse_date, parse_handle},
};

/// Most tasks one event can pause.
pub const MAX_EVENT_PAUSES: usize = 50;

/// The request values of `create_event`, all as typed (text).
#[derive(Debug, Clone, Copy)]
pub struct EventForm<'a> {
    /// The event name.
    pub name: &'a str,
    /// First day (date text).
    pub start: &'a str,
    /// Last day (date text).
    pub end: &'a str,
    /// Tag handles separated by whitespace.
    pub tags: &'a str,
    /// Handles of the recurring tasks to pause, separated by whitespace.
    pub pauses: &'a str,
}

/// A validated event, ready to store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewEvent {
    /// The trimmed name.
    pub name: String,
    /// The lowercase name, unique.
    pub name_key: String,
    /// First day of the event.
    pub start: CalDate,
    /// Last day of the event.
    pub end: CalDate,
    /// The distinct tag handles (1 to 10).
    pub tags: Vec<String>,
    /// The distinct task handles to pause (0 to [`MAX_EVENT_PAUSES`]).
    pub pauses: Vec<String>,
}

/// A required date: empty text is [`DateError::Invalid`].
fn required_date(raw: &str) -> Result<CalDate, DateError> {
    parse_date(raw)?.ok_or(DateError::Invalid)
}

/// Parses the task handles to pause: each must be well formed (else
/// [`TaskError::Gone`]), duplicates count once, at most [`MAX_EVENT_PAUSES`]
/// remain ([`ViewError::EventPauses`]).
pub fn parse_pause_handles(raw: &str) -> Result<Vec<String>, TaskError> {
    let mut handles: Vec<String> = Vec::new();
    for word in raw.split_whitespace() {
        let handle = parse_handle(word).ok_or(TaskError::Gone)?;
        if !handles.contains(&handle) {
            handles.push(handle);
        }
    }
    if handles.len() > MAX_EVENT_PAUSES {
        return Err(ViewError::EventPauses.into());
    }
    Ok(handles)
}

/// Validates all `create_event` values in this order: name, start, end, date
/// order, tags (format, at most 10, at least one), pauses. Nothing here touches
/// the database.
pub fn validate_event(form: &EventForm<'_>) -> Result<NewEvent, TaskError> {
    let name = validate_name(form.name)?;
    let start = required_date(form.start)?;
    let end = required_date(form.end)?;
    if start > end {
        return Err(DateError::Order.into());
    }
    let tags = parse_tag_handles(form.tags)?;
    if tags.is_empty() {
        return Err(ViewError::EventTags.into());
    }
    let pauses = parse_pause_handles(form.pauses)?;
    Ok(NewEvent {
        name_key: name_key(&name),
        name,
        start,
        end,
        tags,
        pauses,
    })
}
