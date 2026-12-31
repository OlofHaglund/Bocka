//! The calls that can wait on a device, and the field each of them sets.

use serde::{Deserialize, Serialize};

use crate::tasks::{
    action_api::SaveTaskActions,
    actions::Trigger,
    api::{CreateTask, SetTaskCompleted, UpdateTaskDates, UpdateTaskDescription, UpdateTaskTitle},
    book::{Book, Moment, records::SETTINGS_ID},
    calls::Change,
    completed_api::{ReopenTask, SetKeepCompleted},
    delay_api::DelayTask,
    delete_api::{DeleteEvent, DeleteTask, DeleteView, UndoDeleteTask},
    error::TaskError,
    event_api::{CreateEvent, DeleteOldEvents, SetTaskEventPhase, UpdateEvent},
    order_api::MoveTask,
    pin_api::SetPinned,
    subtask_api::{CreateSubtask, SetTaskParent},
    tag_api::{AddTaskTag, DeleteTag, RemoveTaskTag, RenameTag},
    template_api::{
        CreateTaskFromTemplate, DeleteTemplate, SaveEventAsTemplate, SaveEventTemplate,
        SaveTaskAsTemplate, SaveTaskTemplate,
    },
    timer_api::{StartTimer, StopTimer},
    validation::parse_handle,
    view_api::{CreateView, UpdateView},
};

/// Makes [`Op`] from the names of the calls.
macro_rules! ops {
    ($($call:ident),* $(,)?) => {
        /// Any call that changes the tasks. Its names and arguments are stored on devices:
        /// never rename one, only add optional arguments.
        #[derive(Debug, Clone, Serialize, Deserialize)]
        #[expect(missing_docs, reason = "each is documented as a server function")]
        pub enum Op {
            $($call($call),)*
        }

        impl Op {
            /// Makes the change; the answer for the page is dropped.
            pub fn run(self, book: &mut Book, now: Moment<'_>) -> Result<(), TaskError> {
                match self {
                    $(Self::$call(call) => call.change(book, now).map(drop),)*
                }
            }
        }

        $(impl From<$call> for Op {
            fn from(call: $call) -> Self {
                Self::$call(call)
            }
        })*
    };
}

ops!(
    AddTaskTag,
    CreateEvent,
    CreateSubtask,
    CreateTask,
    CreateTaskFromTemplate,
    CreateView,
    DelayTask,
    DeleteEvent,
    DeleteOldEvents,
    DeleteTag,
    DeleteTask,
    DeleteTemplate,
    DeleteView,
    MoveTask,
    RemoveTaskTag,
    RenameTag,
    ReopenTask,
    SaveEventAsTemplate,
    SaveEventTemplate,
    SaveTaskActions,
    SaveTaskAsTemplate,
    SaveTaskTemplate,
    SetKeepCompleted,
    SetPinned,
    SetTaskCompleted,
    SetTaskEventPhase,
    SetTaskParent,
    StartTimer,
    StopTimer,
    UndoDeleteTask,
    UpdateEvent,
    UpdateTaskDates,
    UpdateTaskDescription,
    UpdateTaskTitle,
    UpdateView,
);

/// The names of the fields that have a time of their own ([`super::times`]). They are part
/// of the stored data.
pub mod field {
    /// The title of a task.
    pub const TITLE: &str = "title";
    /// The description of a task.
    pub const DESCRIPTION: &str = "description";
    /// The dates, the reminder and the repeat rule of a task.
    pub const DATES: &str = "dates";
    /// Whether a task is checked.
    pub const DONE: &str = "done";
    /// The place of a task in the lists.
    pub const PLACE: &str = "place";
    /// The parent of a subtask.
    pub const PARENT: &str = "parent";
    /// What happens when a task is checked.
    pub const ACTIONS: &str = "actions";
    /// What happens when the time of a timer is up.
    pub const TIMER_ACTIONS: &str = "timer_actions";
    /// The timer of a task.
    pub const TIMER: &str = "timer";
    /// The place at the top of the pane.
    pub const PIN: &str = "pin";
    /// Everything else of a view, an event, a template or a tag.
    pub const ALL: &str = "all";
    /// Whether completed tasks are kept.
    pub const KEEP: &str = "keep";

    /// The phase of a task in the event `id`.
    pub fn phase(id: &str) -> String {
        format!("phase:{id}")
    }

    /// Whether a task has the tag `id`.
    pub fn tag(id: &str) -> String {
        format!("tag:{id}")
    }
}

impl Op {
    /// The record and the field that this sets to a value; `None` for a change that doesn't
    /// replace anything, such as a new record.
    pub fn field(&self, book: &Book) -> Option<(String, String)> {
        let (handle, field) = match self {
            Self::UpdateTaskTitle(call) => (&call.task, field::TITLE.into()),
            Self::UpdateTaskDescription(call) => (&call.task, field::DESCRIPTION.into()),
            Self::UpdateTaskDates(call) => (&call.task, field::DATES.into()),
            Self::DelayTask(call) => (&call.task, field::DATES.into()),
            Self::SetTaskCompleted(call) => (&call.task, field::DONE.into()),
            Self::ReopenTask(call) => (&call.task, field::DONE.into()),
            Self::MoveTask(call) => (&call.task, field::PLACE.into()),
            Self::SetTaskParent(call) => (&call.task, field::PARENT.into()),
            Self::StartTimer(call) => (&call.task, field::TIMER.into()),
            Self::StopTimer(call) => (&call.task, field::TIMER.into()),
            Self::SaveTaskActions(call) => {
                let field = match Trigger::parse(&call.trigger)? {
                    Trigger::Completed => field::ACTIONS,
                    Trigger::TimerEnded => field::TIMER_ACTIONS,
                };
                (&call.task, field.into())
            }
            Self::SetTaskEventPhase(call) => {
                (&call.task, field::phase(&parse_handle(&call.event)?))
            }
            Self::RemoveTaskTag(call) => (&call.task, field::tag(&parse_handle(&call.tag)?)),
            Self::AddTaskTag(call) => {
                let key = crate::tasks::tags::name_key(&call.name);
                (&call.task, field::tag(book.tag_by_key(&key)?))
            }
            Self::RenameTag(call) => (&call.tag, field::ALL.into()),
            Self::UpdateView(call) => (&call.view, field::ALL.into()),
            Self::UpdateEvent(call) => (&call.event, field::ALL.into()),
            Self::SaveTaskTemplate(call) => (&call.id, field::ALL.into()),
            Self::SaveEventTemplate(call) => (&call.id, field::ALL.into()),
            Self::SetPinned(call) => {
                let (_, handle) = call.view.split_once(':')?;
                return Some((parse_handle(handle)?, field::PIN.into()));
            }
            Self::SetKeepCompleted(_) => return Some((SETTINGS_ID.into(), field::KEEP.into())),
            Self::CreateEvent(_)
            | Self::CreateSubtask(_)
            | Self::CreateTask(_)
            | Self::CreateTaskFromTemplate(_)
            | Self::CreateView(_)
            | Self::DeleteEvent(_)
            | Self::DeleteOldEvents(_)
            | Self::DeleteTag(_)
            | Self::DeleteTask(_)
            | Self::DeleteTemplate(_)
            | Self::DeleteView(_)
            | Self::SaveEventAsTemplate(_)
            | Self::SaveTaskAsTemplate(_)
            | Self::UndoDeleteTask(_) => return None,
        };
        Some((parse_handle(handle)?, field))
    }
}
