//! Input rules for custom views (VL002, `design/views.md`): name, combination
//! setting, tags, the two date ranges and the rolling window. Pure functions, no
//! database.

use super::{
    error::TaskError,
    tags::{TAGS_PER_TASK, TagError, name_key},
    validation::{CalDate, DateError, has_hidden_chars, parse_date, parse_handle},
};

/// Longest view name, in characters.
pub const NAME_MAX: usize = 50;
/// Most tags in one view.
pub const MAX_VIEW_TAGS: usize = TAGS_PER_TASK;
/// Largest rolling window, in days.
pub const WINDOW_MAX: i32 = 365;

/// Everything that can go wrong with a view (the date and tag errors reuse the
/// codes of the task model and of tags).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewError {
    /// The name is empty after trimming.
    NameEmpty,
    /// The name is longer than [`NAME_MAX`] characters.
    NameLong,
    /// The name has a control or hidden character.
    NameChars,
    /// A view already exists with this name (ignoring case).
    NameTaken,
    /// No condition at all.
    Empty,
    /// The combination setting is not `all` or `any`.
    Mode,
    /// The window basis or number of days is wrong, or only one of them is given.
    Window,
    /// More than [`MAX_VIEW_TAGS`] distinct tags.
    Tags,
    /// The instance already has the maximum number of views.
    Limit,
    /// The instance already has the maximum number of events (EV001).
    EventLimit,
    /// Too many views or events created in the last minute.
    Rate,
    /// An event has no tag (EV001).
    EventTags,
}

impl ViewError {
    /// The error code shown through `tasks::messages`.
    pub fn code(self) -> &'static str {
        match self {
            Self::NameEmpty => "view_name_empty",
            Self::NameLong => "view_name_long",
            Self::NameChars => "view_name_chars",
            Self::NameTaken => "view_name_taken",
            Self::Empty => "view_empty",
            Self::Mode => "view_mode",
            Self::Window => "view_window",
            Self::Tags => "view_tags",
            Self::Limit => "view_limit",
            Self::EventLimit => "event_limit",
            Self::Rate => "view_rate",
            Self::EventTags => "event_tags",
        }
    }
}

/// How the conditions of a view combine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchMode {
    /// Every present condition must match (AND).
    All,
    /// At least one present condition must match (OR).
    Any,
}

impl MatchMode {
    /// The stored and submitted value, `all` or `any`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Any => "any",
        }
    }
}

/// Which date the rolling window looks at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowBasis {
    /// The due date.
    Due,
    /// The start date.
    Start,
}

impl WindowBasis {
    /// The stored and submitted value, `due` or `start`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Due => "due",
            Self::Start => "start",
        }
    }
}

/// An inclusive date range with an optional start and an optional end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct DateRange {
    /// First day (inclusive); `None`: no lower bound.
    pub from: Option<CalDate>,
    /// Last day (inclusive); `None`: no upper bound.
    pub to: Option<CalDate>,
}

impl DateRange {
    /// True when at least one end is set: the range is a condition.
    pub fn is_set(&self) -> bool {
        self.from.is_some() || self.to.is_some()
    }

    /// True when `day` lies in the range; no day lies in none.
    pub fn contains(&self, day: Option<CalDate>) -> bool {
        day.is_some_and(|day| {
            self.from.is_none_or(|from| day >= from) && self.to.is_none_or(|to| day <= to)
        })
    }

    /// The day, when the range is exactly one.
    pub fn single_day(&self) -> Option<CalDate> {
        self.from.filter(|_| self.from == self.to)
    }
}

/// The request values of `create_view`, all as typed (text).
#[derive(Debug, Clone, Copy)]
pub struct ViewForm<'a> {
    /// The view name.
    pub name: &'a str,
    /// `all` or `any`.
    pub match_mode: &'a str,
    /// Tag handles separated by whitespace.
    pub tags: &'a str,
    /// Start range, first day (date text, empty: none).
    pub start_from: &'a str,
    /// Start range, last day.
    pub start_to: &'a str,
    /// Due range, first day.
    pub due_from: &'a str,
    /// Due range, last day.
    pub due_to: &'a str,
    /// `due`, `start` or empty.
    pub window_basis: &'a str,
    /// The number of days as text, or empty.
    pub window_days: &'a str,
}

/// A validated view, ready to store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewView {
    /// The trimmed name.
    pub name: String,
    /// The lowercase name, unique.
    pub name_key: String,
    /// How the conditions combine.
    pub mode: MatchMode,
    /// The start date range.
    pub start: DateRange,
    /// The due date range.
    pub due: DateRange,
    /// The rolling window: basis and days (1 to 365).
    pub window: Option<(WindowBasis, i32)>,
    /// The distinct tag handles (lowercase UUIDs), in the order given.
    pub tags: Vec<String>,
}

/// Trims and checks a view name: 1 to [`NAME_MAX`] characters, no control or
/// hidden characters. Returns the trimmed name.
pub fn validate_name(raw: &str) -> Result<String, ViewError> {
    let name = raw.trim_matches(char::is_whitespace);
    if name.is_empty() {
        return Err(ViewError::NameEmpty);
    }
    if name.chars().take(NAME_MAX + 1).count() > NAME_MAX {
        return Err(ViewError::NameLong);
    }
    if name.chars().any(char::is_control) || has_hidden_chars(name) {
        return Err(ViewError::NameChars);
    }
    Ok(name.to_owned())
}

/// Parses `all` or `any` (exact, lowercase).
pub fn parse_mode(raw: &str) -> Result<MatchMode, ViewError> {
    match raw {
        "all" => Ok(MatchMode::All),
        "any" => Ok(MatchMode::Any),
        _ => Err(ViewError::Mode),
    }
}

/// Parses the rolling window: both empty is no window; otherwise the basis is
/// exactly `due` or `start` and the days are 1 to 5 ASCII digits with a value of
/// 1 to [`WINDOW_MAX`]. Anything else, or only one of the two, is
/// [`ViewError::Window`].
pub fn parse_window(basis: &str, days: &str) -> Result<Option<(WindowBasis, i32)>, ViewError> {
    if basis.is_empty() && days.is_empty() {
        return Ok(None);
    }
    let basis = match basis {
        "due" => WindowBasis::Due,
        "start" => WindowBasis::Start,
        _ => return Err(ViewError::Window),
    };
    let digits_ok = (1..=5).contains(&days.len()) && days.bytes().all(|b| b.is_ascii_digit());
    let value: i32 = days.parse().map_err(|_| ViewError::Window)?;
    if !digits_ok || !(1..=WINDOW_MAX).contains(&value) {
        return Err(ViewError::Window);
    }
    Ok(Some((basis, value)))
}

/// Parses one date range: each end by the date rules of the task model, then
/// `from` must not be after `to` ([`DateError::Order`]).
pub fn parse_range(from: &str, to: &str) -> Result<DateRange, DateError> {
    let from = parse_date(from)?;
    let to = parse_date(to)?;
    if let (Some(a), Some(b)) = (from, to)
        && a > b
    {
        return Err(DateError::Order);
    }
    Ok(DateRange { from, to })
}

/// Parses the tag handles separated by whitespace: each must be a well-formed
/// handle (else [`TagError::Gone`]), duplicates count once, and at most
/// [`MAX_VIEW_TAGS`] remain ([`ViewError::Tags`]).
pub fn parse_tag_handles(raw: &str) -> Result<Vec<String>, TaskError> {
    let mut handles: Vec<String> = Vec::new();
    for word in raw.split_whitespace() {
        let handle = parse_handle(word).ok_or(TagError::Gone)?;
        if !handles.contains(&handle) {
            handles.push(handle);
        }
    }
    if handles.len() > MAX_VIEW_TAGS {
        return Err(ViewError::Tags.into());
    }
    Ok(handles)
}

/// Validates all `create_view` values in the order of `design/views.md`: name,
/// mode, window, dates (due range, then start range), tags, then at least one
/// condition ([`ViewError::Empty`]). Nothing here touches the database.
pub fn validate_view(form: &ViewForm<'_>) -> Result<NewView, TaskError> {
    let name = validate_name(form.name)?;
    let mode = parse_mode(form.match_mode)?;
    let window = parse_window(form.window_basis, form.window_days)?;
    let due = parse_range(form.due_from, form.due_to)?;
    let start = parse_range(form.start_from, form.start_to)?;
    let tags = parse_tag_handles(form.tags)?;
    if tags.is_empty() && !due.is_set() && !start.is_set() && window.is_none() {
        return Err(ViewError::Empty.into());
    }
    Ok(NewView {
        name_key: name_key(&name),
        name,
        mode,
        start,
        due,
        window,
        tags,
    })
}
