//! The error type shared by the task, tag and view services.

use std::fmt;

use super::{
    actions::ActionError,
    custom_views::ViewError,
    delay::DelayError,
    recurrence::RecurError,
    subtasks::SubtaskError,
    tags::{TagError, TitleInputError},
    templates::TemplateError,
    timers::TimerError,
    validation::{DateError, DescriptionError, RemindError, TitleError},
};

/// Everything that can make creating, editing, listing or checking tasks, tags
/// and views fail.
#[derive(Debug)]
pub enum TaskError {
    /// The title broke a rule.
    Title(TitleError),
    /// A date broke a rule.
    Date(DateError),
    /// The repeat setting broke a rule.
    Recur(RecurError),
    /// The reminder time broke a rule.
    Remind(RemindError),
    /// The description broke a rule.
    Description(DescriptionError),
    /// A tag broke a rule or a limit.
    Tag(TagError),
    /// A view broke a rule or a limit.
    View(ViewError),
    /// A template broke a rule or a limit, or is gone (TK008, EV002).
    Template(TemplateError),
    /// A subtask rule was broken (TK009).
    Subtask(SubtaskError),
    /// An action of a task broke a rule (TK012).
    Action(ActionError),
    /// The timer of a task broke a rule (TK013).
    Timer(TimerError),
    /// The task cannot be delayed (TK011).
    Delay(DelayError),
    /// The push endpoint is not an allowed push-service address (TK006-A1).
    PushEndpoint,
    /// The push subscription keys are malformed.
    PushKeys,
    /// The instance already has the maximum number of active tasks.
    LimitReached,
    /// The instance already has the maximum number of tasks in total.
    TotalReached,
    /// No task has that handle (malformed or unknown).
    Gone,
    /// No view or event has that handle, or the handle names something else
    /// (VL003).
    ViewGone,
    /// The undo token is malformed, unknown, used or expired (TK007).
    UndoGone,
    /// No event has that handle (malformed or unknown; EV001 phases).
    EventGone,
    /// The task is not part of the event: it has none of the event's tags or
    /// their sub tags (EV001 phases).
    EventNotMember,
    /// The phase is not one of `before`, `start_day`, `during`, `after`.
    EventPhase,
    /// Too many tasks created in the last minute.
    RateLimited,
    /// No valid session for the request.
    Unauthenticated,
    /// The `Origin` header did not match this site (CSRF defence).
    OriginRejected,
    /// How long completed tasks are kept is not `month` or `never` (TK016).
    KeepInvalid,
    /// Database failure; details stay in the log.
    Internal(String),
}

impl TaskError {
    /// Short code for the `?error=` query parameter (see [`super::messages`]).
    pub fn code(&self) -> &'static str {
        match self {
            Self::Title(TitleError::Empty) => "title_empty",
            Self::Title(TitleError::TooLong) => "title_long",
            Self::Title(TitleError::BadChars) => "title_chars",
            Self::Date(DateError::Invalid) => "date_invalid",
            Self::Date(DateError::Range) => "date_range",
            Self::Date(DateError::Order) => "date_order",
            Self::Recur(RecurError::Invalid) => "recur_invalid",
            Self::Recur(RecurError::NeedsDue) => "recur_needs_due",
            Self::Remind(RemindError::Invalid) => "remind_invalid",
            Self::Remind(RemindError::NeedsDue) => "remind_needs_due",
            Self::PushEndpoint => "push_endpoint",
            Self::PushKeys => "push_keys",
            Self::Description(DescriptionError::TooLong) => "description_long",
            Self::Description(DescriptionError::BadChars) => "description_chars",
            Self::Tag(e) => e.code(),
            Self::View(e) => e.code(),
            Self::Template(e) => e.code(),
            Self::Subtask(e) => e.code(),
            Self::Action(e) => e.code(),
            Self::Timer(e) => e.code(),
            Self::Delay(e) => e.code(),
            Self::Unauthenticated => "unauthenticated",
            Self::LimitReached => "task_limit",
            Self::TotalReached => "task_total",
            Self::Gone => "task_gone",
            Self::ViewGone => "view_gone",
            Self::UndoGone => "undo_gone",
            Self::EventGone => "event_gone",
            Self::EventNotMember => "event_not_member",
            Self::EventPhase => "event_phase",
            Self::RateLimited => "task_rate",
            Self::OriginRejected => "origin",
            Self::KeepInvalid => "keep_invalid",
            Self::Internal(_) => "server",
        }
    }
}

impl fmt::Display for TaskError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Internal(detail) => write!(f, "internal error: {detail}"),
            other => write!(f, "{}", other.code()),
        }
    }
}

impl std::error::Error for TaskError {}

impl From<TitleError> for TaskError {
    fn from(err: TitleError) -> Self {
        Self::Title(err)
    }
}

impl From<ActionError> for TaskError {
    fn from(err: ActionError) -> Self {
        Self::Action(err)
    }
}

impl From<TimerError> for TaskError {
    fn from(err: TimerError) -> Self {
        Self::Timer(err)
    }
}

impl From<DateError> for TaskError {
    fn from(err: DateError) -> Self {
        Self::Date(err)
    }
}

impl From<RecurError> for TaskError {
    fn from(err: RecurError) -> Self {
        Self::Recur(err)
    }
}

impl From<RemindError> for TaskError {
    fn from(err: RemindError) -> Self {
        Self::Remind(err)
    }
}

impl From<DescriptionError> for TaskError {
    fn from(err: DescriptionError) -> Self {
        Self::Description(err)
    }
}

impl From<TagError> for TaskError {
    fn from(err: TagError) -> Self {
        Self::Tag(err)
    }
}

impl From<ViewError> for TaskError {
    fn from(err: ViewError) -> Self {
        Self::View(err)
    }
}

impl From<TemplateError> for TaskError {
    fn from(err: TemplateError) -> Self {
        Self::Template(err)
    }
}

impl From<SubtaskError> for TaskError {
    fn from(err: SubtaskError) -> Self {
        Self::Subtask(err)
    }
}

impl From<DelayError> for TaskError {
    fn from(err: DelayError) -> Self {
        Self::Delay(err)
    }
}

impl From<TitleInputError> for TaskError {
    fn from(err: TitleInputError) -> Self {
        match err {
            TitleInputError::Title(e) => Self::Title(e),
            TitleInputError::Tag(e) => Self::Tag(e),
        }
    }
}

impl From<sqlx::Error> for TaskError {
    fn from(err: sqlx::Error) -> Self {
        Self::Internal(format!("database: {err}"))
    }
}

impl From<crate::storage::StorageError> for TaskError {
    fn from(err: crate::storage::StorageError) -> Self {
        Self::Internal(err.to_string())
    }
}

impl From<crate::auth::error::AuthError> for TaskError {
    /// Origin rejections keep their meaning; anything else is internal.
    fn from(err: crate::auth::error::AuthError) -> Self {
        use crate::auth::error::AuthError;
        match err {
            AuthError::OriginRejected => Self::OriginRejected,
            other => Self::Internal(other.to_string()),
        }
    }
}
