//! Actions of a task (TK012, `design/actions.md`): what Bocka does by itself when a
//! trigger fires. The pure part: triggers, types and the rules of their settings, used
//! when they are saved, restored from a backup and run. The types sent to the page
//! are also compiled for the browser.

use serde::{Deserialize, Serialize};

/// Most actions one trigger of a task can have.
pub const MAX_ACTIONS: usize = 10;

/// When the actions run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    /// The task is checked.
    Completed,
    /// The time of the task's timer is up (TK013).
    TimerEnded,
}

impl Trigger {
    /// Parses the stored and sent word; anything else is `None`.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "completed" => Some(Self::Completed),
            "timer_ended" => Some(Self::TimerEnded),
            _ => None,
        }
    }

    /// The stored and sent word.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::TimerEnded => "timer_ended",
        }
    }
}

/// What an action does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionKind {
    /// Creates a new task.
    CreateTask,
    /// Changes the title of the task (TK014).
    ChangeTitle,
    /// Notifies the owner's devices (TK014).
    Notify,
}

impl ActionKind {
    /// All types in the order of the dialog's list.
    pub const ALL: [Self; 3] = [Self::CreateTask, Self::ChangeTitle, Self::Notify];

    /// The text shown to the owner.
    pub fn label(self) -> &'static str {
        match self {
            Self::CreateTask => "Create a new task",
            Self::ChangeTitle => "Change the title",
            Self::Notify => "Notify my devices",
        }
    }

    /// Parses the stored and sent word; anything else is `None`.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "create_task" => Some(Self::CreateTask),
            "change_title" => Some(Self::ChangeTitle),
            "notify" => Some(Self::Notify),
            _ => None,
        }
    }

    /// The stored and sent word.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CreateTask => "create_task",
            Self::ChangeTitle => "change_title",
            Self::Notify => "notify",
        }
    }
}

/// One action of a task as sent to the detail view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskAction {
    /// The type ([`ActionKind`] word).
    pub kind: String,
    /// The title of the new task with its `#tag` words, or the new title; empty for
    /// `notify`. Render as text only.
    pub text: String,
    /// The due date in days from the day the trigger fires; `None` for no due date.
    pub days: Option<i32>,
}

/// Why actions were refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionError {
    /// An unknown trigger or type, or a line of the wrong shape.
    Invalid,
    /// The days are not a whole number from 0 to 365.
    Days,
    /// More than [`MAX_ACTIONS`] actions.
    Limit,
    /// A new title has a `#tag` word (TK014).
    Tag,
}

impl ActionError {
    /// The error code (texts in `messages`).
    pub fn code(self) -> &'static str {
        match self {
            Self::Invalid => "action_invalid",
            Self::Days => "action_days",
            Self::Limit => "action_limit",
            Self::Tag => "action_tag",
        }
    }
}

/// A validated action, ready to store or run.
#[cfg(feature = "ssr")]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Action {
    /// What it does.
    pub kind: ActionKind,
    /// The title of the new task with its `#tag` words, or the new title; empty for
    /// `notify`.
    pub text: String,
    /// The due date in days from the day the trigger fires.
    pub days: Option<i32>,
}

/// Checks one action from its parts as text: the type (`action_invalid`); for a new
/// task the title with the rules of a template text (`title_*`, `tag_*`) and the days
/// (`action_days`; empty is none); for a new title the title rules, without `#tag` words
/// (`action_tag`). A field that the type doesn't have must be empty (`action_invalid`).
#[cfg(feature = "ssr")]
pub fn validate_action(
    kind: &str,
    days: &str,
    text: &str,
) -> Result<Action, super::error::TaskError> {
    use super::{
        tags::parse_title,
        templates::{parse_offset, validate_template_text},
    };
    let kind = ActionKind::parse(kind).ok_or(ActionError::Invalid)?;
    if (kind != ActionKind::CreateTask && !days.is_empty())
        || (kind == ActionKind::Notify && !text.is_empty())
    {
        return Err(ActionError::Invalid.into());
    }
    let text = match kind {
        ActionKind::CreateTask => validate_template_text(text)?,
        ActionKind::ChangeTitle => {
            let parsed = parse_title(text)?;
            if !parsed.tags.is_empty() {
                return Err(ActionError::Tag.into());
            }
            parsed.title
        }
        ActionKind::Notify => String::new(),
    };
    Ok(Action {
        kind,
        text,
        days: parse_offset(days).map_err(|_| ActionError::Days)?,
    })
}

/// Parses the `actions` field of `save_task_actions`: one action per line, each the
/// type, a tab, the days, a tab and the title. An empty field has no actions. More than
/// [`MAX_ACTIONS`] lines is `action_limit`.
#[cfg(feature = "ssr")]
pub fn parse_actions(raw: &str) -> Result<Vec<Action>, super::error::TaskError> {
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    let lines: Vec<&str> = raw.split('\n').take(MAX_ACTIONS + 1).collect();
    if lines.len() > MAX_ACTIONS {
        return Err(ActionError::Limit.into());
    }
    lines
        .into_iter()
        .map(|line| {
            let mut parts = line.splitn(3, '\t');
            let (Some(kind), Some(days), Some(text)) = (parts.next(), parts.next(), parts.next())
            else {
                return Err(ActionError::Invalid.into());
            };
            validate_action(kind, days, text)
        })
        .collect()
}
