//! The views of the task list (VL001, TA002, VL002, `design/views.md`): the three
//! default ones fixed in code, a tag view and a custom view named by a handle.
//! Compiled for the server and the browser, because the pane builds its links
//! from it.

use super::validation::parse_handle;

/// A view of the task list. The enum selects one of several fixed SQL texts; the
/// request value itself never reaches SQL as text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum View {
    /// Tasks due today or earlier.
    Today,
    /// Tasks due tomorrow.
    Tomorrow,
    /// Every active task.
    All,
    /// Every task with one tag; the value is the tag's handle (lowercase UUID).
    Tag(String),
    /// A custom view; the value is the view's handle (lowercase UUID).
    Custom(String),
    /// An event (EV001); the value is the event's handle (lowercase UUID).
    Event(String),
}

impl View {
    /// The three default views in pane order.
    pub const DEFAULTS: [View; 3] = [View::Today, View::Tomorrow, View::All];

    /// Parses the `view` request value: an exact, lowercase match of `today`,
    /// `tomorrow` or `all`, or the exact prefix `tag:`, `custom:` or `event:` followed by a
    /// UUID in `8-4-4-4-12` form (any case; stored lowercase). Anything else
    /// (missing, other case, padded, hostile) is [`View::Today`]; the raw value is
    /// never kept. Whether a handle exists is checked later.
    pub fn parse(raw: &str) -> View {
        match raw {
            "tomorrow" => View::Tomorrow,
            "all" => View::All,
            _ => {
                if let Some(handle) = raw.strip_prefix("tag:").and_then(parse_handle) {
                    View::Tag(handle)
                } else if let Some(handle) = raw.strip_prefix("custom:").and_then(parse_handle) {
                    View::Custom(handle)
                } else if let Some(handle) = raw.strip_prefix("event:").and_then(parse_handle) {
                    View::Event(handle)
                } else {
                    View::Today
                }
            }
        }
    }

    /// The canonical URL value (`?view=<value>`).
    pub fn to_value(&self) -> String {
        match self {
            View::Today => "today".to_owned(),
            View::Tomorrow => "tomorrow".to_owned(),
            View::All => "all".to_owned(),
            View::Tag(handle) => format!("tag:{handle}"),
            View::Custom(handle) => format!("custom:{handle}"),
            View::Event(handle) => format!("event:{handle}"),
        }
    }

    /// The name of a default view shown in the pane (`None` for tag, custom and event
    /// views, whose names are user text read from the database).
    pub fn label(&self) -> Option<&'static str> {
        match self {
            View::Today => Some("Today"),
            View::Tomorrow => Some("Tomorrow"),
            View::All => Some("All"),
            View::Tag(_) | View::Custom(_) | View::Event(_) => None,
        }
    }
}
