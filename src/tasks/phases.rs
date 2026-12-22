//! Event phases (EV001 update, `design/events.md` "Phases"): the part of an event
//! a task belongs to (Before, On the start day, During, After), the due dates that
//! fit each phase, and the due date a template line gives in each phase. Pure
//! functions, also compiled for the browser (the event view's marker, the
//! create form's phase select and the due dates of the create-event dialog's
//! template lines).

use super::{
    recurrence::add_days,
    validation::{CalDate, DATE_MAX},
};

/// The phase of a task in one event. `Before` is the default and is not stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Phase {
    /// Done before the event starts (due before the start).
    #[default]
    Before,
    /// Done on the day the event starts (due on the start).
    StartDay,
    /// Done during the event (due from the start to the end).
    During,
    /// Done after the event (due after the end).
    After,
}

impl Phase {
    /// All phases in the order of the event view's sections.
    pub const ALL: [Phase; 4] = [Phase::Before, Phase::StartDay, Phase::During, Phase::After];

    /// Parses the stored and sent word (`before`, `start_day`, `during`, `after`).
    /// Exact lower-case words only; anything else (other case, spaces, numbers,
    /// empty) is `None`.
    pub fn parse(raw: &str) -> Option<Phase> {
        match raw {
            "before" => Some(Phase::Before),
            "start_day" => Some(Phase::StartDay),
            "during" => Some(Phase::During),
            "after" => Some(Phase::After),
            _ => None,
        }
    }

    /// The stored and sent word.
    pub fn as_str(self) -> &'static str {
        match self {
            Phase::Before => "before",
            Phase::StartDay => "start_day",
            Phase::During => "during",
            Phase::After => "after",
        }
    }

    /// The text shown to the owner (section headings and select options).
    pub fn label(self) -> &'static str {
        match self {
            Phase::Before => "Before",
            Phase::StartDay => "On the start day",
            Phase::During => "During",
            Phase::After => "After",
        }
    }

    /// Whether the due date `due` fits this phase of an event from `start` to `end`
    /// (all canonical `YYYY-MM-DD`, so text order is date order): `before` due <
    /// start, `start_day` due = start, `during` start ≤ due ≤ end, `after` due >
    /// end.
    pub fn fits(self, due: &str, start: &str, end: &str) -> bool {
        match self {
            Phase::Before => due < start,
            Phase::StartDay => due == start,
            Phase::During => start <= due && due <= end,
            Phase::After => due > end,
        }
    }

    /// The due date of a task line of an event template in this phase, with `days`
    /// its number of days, for an event from `start` to `end`: `before` start − N,
    /// `start_day` the start (its N is 0), `during` start + N but at most the end
    /// (the event may be shorter than its template), `after` end + 1 + N.
    /// `None` without a number (no due date) or past the calendar's arithmetic.
    pub fn line_due(self, days: Option<i32>, start: CalDate, end: CalDate) -> Option<CalDate> {
        let n = i64::from(days?);
        match self {
            Phase::Before => add_days(start, -n),
            Phase::StartDay => Some(start),
            Phase::During => add_days(start, n).map(|due| due.min(end)),
            Phase::After => add_days(end, n + 1),
        }
    }

    /// The due date a task line shows in the create-event dialog (EV002 update,
    /// `design/templates.md` "Listing the task lines") once a start date is chosen:
    /// with an end date exactly [`Self::line_due`], the date `create_event` gives
    /// the task; without one, `before` and `start_day` are already known, `during`
    /// is start + N (the cap at the end comes with the end) and `after` is `None`.
    pub fn line_due_preview(
        self,
        days: Option<i32>,
        start: CalDate,
        end: Option<CalDate>,
    ) -> Option<CalDate> {
        match end {
            Some(end) => self.line_due(days, start, end),
            None if self == Phase::After => None,
            None => self.line_due(days, start, DATE_MAX),
        }
    }
}

/// The marker of an active task in an event view: "No due date" without a due
/// date, "Due date outside this phase" when the due date does not fit the task's
/// phase, nothing when it fits. A warning only: nothing is moved.
pub fn marker(phase: Phase, due: Option<&str>, start: &str, end: &str) -> Option<&'static str> {
    match due {
        None => Some("No due date"),
        Some(due) if !phase.fits(due, start, end) => Some("Due date outside this phase"),
        Some(_) => None,
    }
}
