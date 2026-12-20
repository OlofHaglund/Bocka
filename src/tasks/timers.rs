//! The timer of a task (TK013, `design/timer.md`): the rules of its length and the text
//! of the time left. Pure functions and the data sent to the page; also compiled for
//! the browser.

use serde::{Deserialize, Serialize};

/// The longest timer in minutes (24 hours).
pub const MAX_MINUTES: i32 = 24 * 60;

/// Why a timer was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimerError {
    /// The length is not a whole number from 1 to [`MAX_MINUTES`].
    Invalid,
    /// The task is checked.
    Checked,
}

impl TimerError {
    /// The error code (texts in `messages`).
    pub fn code(self) -> &'static str {
        match self {
            Self::Invalid => "timer_invalid",
            Self::Checked => "timer_checked",
        }
    }
}

/// Parses a length in minutes: 1 to 4 digits, 1 to [`MAX_MINUTES`].
pub fn parse_minutes(raw: &str) -> Result<i32, TimerError> {
    number(raw)
        .filter(|minutes| (1..=MAX_MINUTES).contains(minutes))
        .ok_or(TimerError::Invalid)
}

/// 1 to 4 digits as a number.
fn number(raw: &str) -> Option<i32> {
    let digits = (1..=4).contains(&raw.len()) && raw.bytes().all(|b| b.is_ascii_digit());
    digits.then(|| raw.parse().ok()).flatten()
}

/// The `minutes` field of `start_timer` from the two fields of the dialog. An empty
/// field counts as 0; anything that is not a number gives an empty text, which the
/// server refuses.
pub fn minutes_field(hours: &str, minutes: &str) -> String {
    let part = |raw: &str| match raw.trim() {
        "" => Some(0),
        raw => number(raw),
    };
    match (part(hours), part(minutes)) {
        (Some(hours), Some(minutes)) => (hours * 60 + minutes).to_string(),
        _ => String::new(),
    }
}

/// The time left as text: `4:05`, or `1:04:05` from an hour; never below `0:00`.
pub fn left_text(seconds: i64) -> String {
    let seconds = seconds.max(0);
    let (hours, minutes, rest) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{rest:02}")
    } else {
        format!("{minutes}:{rest:02}")
    }
}

/// A running timer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunningTimer {
    /// The task's handle.
    pub task: String,
    /// When the time is up, in Unix seconds.
    pub ends_at: i64,
}

/// A timer whose time was up recently, for the popup.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct EndedTimer {
    /// The task's handle.
    pub task: String,
    /// The task's title; render as text only.
    pub title: String,
    /// When it ended, in Unix seconds (with the handle it names a dismissed line).
    pub ended_at: i64,
    /// The error code when the timer's actions could not run.
    pub failed: Option<String>,
}

/// All timers the page shows.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimerStatus {
    /// The server's clock in Unix seconds: the page counts down with it.
    pub now: i64,
    /// The running timers, the first to end first.
    pub running: Vec<RunningTimer>,
    /// The timers that ended in the last 12 hours, the latest first.
    pub ended: Vec<EndedTimer>,
}
