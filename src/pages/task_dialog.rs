//! The task detail view (TK004, TK005, TA001): a modal dialog with the title,
//! description, due and start date, tags and a completion checkbox, all saved
//! automatically (`design/conventions.md`, "Dialogs and auto-save").
//!
//! The dialog is built on the client after `get_task_detail` returns, so the
//! description is never part of the server-rendered page. Saves go through one
//! queue: a change made while a save is in flight waits and runs after it, in
//! order, and a newer value of the same field replaces an older waiting one, so an
//! old answer can never overwrite a newer value. The state lives in the page, not
//! in the dialog's content, so a save that finishes after the dialog closed is
//! harmless. User text is set through element properties or as text nodes only.
//! "Save as template" (TK008) goes through the same queue, so it saves the task as
//! it is after the changes made before it.
//!
//! Subtasks (TK009): the dialog of a task that is not a subtask has a Subtasks
//! section ([`super::subtasks::SubtaskSection`]); a subtask opens in the same
//! dialog, which then shows "Subtask of <parent>" with a "Back to <parent>" button
//! and no Repeat section. Checking a parent with open subtasks asks "Are all
//! subtasks done?" first.
//!
//! A description is shown rendered as Markdown ([`super::markdown`]) when it is not
//! being edited; the Edit button or a click on the rendered text (not on a link)
//! switches to the text area. Leaving the text area saves, and the rendered block
//! comes back once the save worked; a failed save stays in edit mode.

use std::collections::VecDeque;

use leptos::{html, prelude::*, task::spawn_local, web_sys::Element};

use super::{
    actions::{ActionLines, ActionsSection},
    browser,
    date_picker::{DateField, RepeatState},
    dialog::Modal,
    markdown::Markdown,
    subtasks::{SubtaskConfirm, SubtaskSection},
    tag_chips::TagChips,
    tag_suggest::{CreateEntry, Suggest, Suggestion, TagPicker, TagTitleInput},
    timers::TimerControls,
};
use crate::tasks::{
    action_api::save_task_actions,
    actions::Trigger,
    api::TagView,
    api::{
        SubtaskItem, TaskDetail, TaskEvent, TaskRef, error_code, get_task_detail,
        set_task_completed, update_task_dates, update_task_description, update_task_title,
    },
    event_api::set_task_event_phase,
    messages::task_error_message,
    phases::Phase,
    recurrence::RecurText,
    tag_api::{add_task_tag, remove_task_tag},
    template_api::save_task_as_template,
    timer_api::{start_timer, stop_timer},
    timers::minutes_field,
};

/// One change waiting to be saved.
#[derive(Debug, Clone, PartialEq, Eq)]
enum SaveKind {
    /// Save the title field's text.
    Title(String),
    /// Save the description field's text.
    Description(String),
    /// Save the due date, the start date (texts), the repeat rule and the reminder
    /// time together.
    Dates(String, String, RecurText, String),
    /// Add the tag with this name.
    AddTag(String),
    /// Remove the tag with this handle.
    RemoveTag(String),
    /// Set the task's phase in the event with this handle (EV001 phases).
    Phase(String, String),
    /// Save the actions that run when the trigger fires (TK012, TK013), all together.
    Actions(Trigger, String),
    /// Start the timer with this length in minutes (TK013).
    StartTimer(String),
    /// Stop the timer (TK013).
    StopTimer,
    /// Save the task as a new task template (TK008), after the changes before it.
    SaveAsTemplate,
}

/// A change and the task it is for (the dialog may show another task by the time
/// it runs).
#[derive(Debug, Clone, PartialEq, Eq)]
struct SaveOp {
    /// The task's handle.
    task: String,
    /// What to save.
    kind: SaveKind,
}

/// The status line of the dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Status {
    /// Nothing happened yet.
    Idle,
    /// A save is running.
    Saving,
    /// The last save worked.
    Saved,
    /// The last save failed with this error code.
    Failed(String),
}

/// All state of the detail view. It is `Copy` and lives in the page, outside the
/// dialog's content.
#[derive(Clone, Copy)]
pub struct DetailState {
    /// Whether the dialog is open.
    pub open: RwSignal<bool>,
    /// Handle of the task shown, once it was asked for.
    task: RwSignal<Option<String>>,
    /// Error code of a failed load.
    load_error: RwSignal<Option<String>>,
    /// True until the task has loaded.
    loading: RwSignal<bool>,
    /// The title field's text.
    title: RwSignal<String>,
    /// The title field changed and was not saved yet.
    title_dirty: RwSignal<bool>,
    /// The description field's text.
    description: RwSignal<String>,
    /// The description field changed and was not saved yet.
    description_dirty: RwSignal<bool>,
    /// The description is being edited: the text area is shown, not the rendered
    /// Markdown.
    description_editing: RwSignal<bool>,
    /// The text area should take focus (caret at the end) once it is shown.
    description_focus: RwSignal<bool>,
    /// The text area has focus.
    description_focused: StoredValue<bool>,
    /// Due date text.
    due: RwSignal<String>,
    /// Start date text.
    start: RwSignal<String>,
    /// The repeat rule fields.
    repeat: RepeatState,
    /// The reminder time `HH:MM`, empty for none.
    remind: RwSignal<String>,
    /// The task's tags.
    tags: RwSignal<Vec<TagView>>,
    /// The events the task is part of, with its phase in each (EV001 phases).
    events: RwSignal<Vec<TaskEvent>>,
    /// The completion checkbox.
    completed: RwSignal<bool>,
    /// The parent, when the task is a subtask (TK009).
    parent: RwSignal<Option<TaskRef>>,
    /// The subtasks, when the task is not a subtask (TK009).
    subtasks: RwSignal<Vec<SubtaskItem>>,
    /// The actions that run when the task is checked, as edited (TK012).
    actions: ActionLines,
    /// The last save of the actions failed.
    actions_bad: RwSignal<bool>,
    /// The actions that run when the time of the timer is up, as edited (TK013).
    timer_actions: ActionLines,
    /// The last save of the timer's actions failed.
    timer_actions_bad: RwSignal<bool>,
    /// The last start of the timer failed.
    timer_bad: RwSignal<bool>,
    /// The hours field of the timer.
    timer_hours: RwSignal<String>,
    /// The minutes field of the timer.
    timer_minutes: RwSignal<String>,
    /// The last title save failed.
    title_bad: RwSignal<bool>,
    /// The last description save failed.
    description_bad: RwSignal<bool>,
    /// The last dates save failed.
    dates_bad: RwSignal<bool>,
    /// The status line.
    status: RwSignal<Status>,
    /// The result of "Save as template": `Ok` or the error code; `None` before.
    template_note: RwSignal<Option<Result<(), String>>>,
    /// True while a "Save as template" is waiting or running.
    template_pending: RwSignal<bool>,
    /// Changes waiting to be saved.
    queue: StoredValue<VecDeque<SaveOp>>,
    /// True while the queue is being worked off.
    busy: StoredValue<bool>,
    /// Bumped whenever the list behind the dialog must be fetched again.
    pub refresh: RwSignal<u32>,
}

impl DetailState {
    /// A closed dialog with empty fields. `refresh` is the page's counter that
    /// makes the list fetch again.
    pub fn new(refresh: RwSignal<u32>) -> Self {
        Self {
            open: RwSignal::new(false),
            task: RwSignal::new(None),
            load_error: RwSignal::new(None),
            loading: RwSignal::new(false),
            title: RwSignal::new(String::new()),
            title_dirty: RwSignal::new(false),
            description: RwSignal::new(String::new()),
            description_dirty: RwSignal::new(false),
            description_editing: RwSignal::new(false),
            description_focus: RwSignal::new(false),
            description_focused: StoredValue::new(false),
            due: RwSignal::new(String::new()),
            start: RwSignal::new(String::new()),
            repeat: RepeatState::new(),
            remind: RwSignal::new(String::new()),
            tags: RwSignal::new(Vec::new()),
            events: RwSignal::new(Vec::new()),
            completed: RwSignal::new(false),
            parent: RwSignal::new(None),
            subtasks: RwSignal::new(Vec::new()),
            actions: ActionLines::default(),
            actions_bad: RwSignal::new(false),
            timer_actions: ActionLines::default(),
            timer_actions_bad: RwSignal::new(false),
            timer_bad: RwSignal::new(false),
            timer_hours: RwSignal::new(String::new()),
            timer_minutes: RwSignal::new(String::new()),
            title_bad: RwSignal::new(false),
            description_bad: RwSignal::new(false),
            dates_bad: RwSignal::new(false),
            status: RwSignal::new(Status::Idle),
            template_note: RwSignal::new(None),
            template_pending: RwSignal::new(false),
            queue: StoredValue::new(VecDeque::new()),
            busy: StoredValue::new(false),
            refresh,
        }
    }

    /// Opens the dialog for the task `handle` and loads it. The handle stays in
    /// memory only: it is never put in the URL. When the dialog is already open (a
    /// subtask or "Back to <parent>", TK009) the changes still waiting to be saved
    /// are kept: each names its own task.
    pub fn show(self, handle: String) {
        let switching = self.open.get_untracked();
        self.task.set(Some(handle.clone()));
        self.load_error.set(None);
        self.loading.set(true);
        self.status.set(Status::Idle);
        self.title_dirty.set(false);
        self.description_dirty.set(false);
        self.description_editing.set(false);
        self.description_focus.set(false);
        self.description_focused.set_value(false);
        self.title_bad.set(false);
        self.description_bad.set(false);
        self.dates_bad.set(false);
        self.actions_bad.set(false);
        self.timer_actions_bad.set(false);
        self.timer_bad.set(false);
        self.template_note.set(None);
        self.template_pending.set(false);
        self.parent.set(None);
        self.subtasks.set(Vec::new());
        if !switching {
            self.queue.update_value(VecDeque::clear);
        }
        self.open.set(true);
        spawn_local(async move {
            let result = get_task_detail(handle.clone()).await;
            if self.task.get_untracked().as_deref() != Some(handle.as_str()) {
                return;
            }
            match result {
                Ok(detail) => self.fill(detail),
                Err(e) => self.load_error.set(Some(error_code(&e))),
            }
            self.loading.set(false);
        });
    }

    /// Puts every field of `detail` into the dialog.
    fn fill(self, detail: TaskDetail) {
        self.title.set(detail.title);
        self.description.set(detail.description.unwrap_or_default());
        self.due.set(detail.due_date.unwrap_or_default());
        self.start.set(detail.start_date.unwrap_or_default());
        self.repeat
            .set(&RecurText::of_spec(detail.recurrence.as_ref()));
        self.remind.set(detail.remind_at.unwrap_or_default());
        self.tags.set(detail.tags);
        self.events.set(detail.events);
        self.completed.set(detail.completed);
        self.parent.set(detail.parent);
        self.subtasks.set(detail.subtasks);
        self.actions.fill(detail.actions);
        self.timer_actions.fill(detail.timer_actions);
        let part = |n: i32| if n > 0 { n.to_string() } else { String::new() };
        let minutes = detail.timer_minutes.unwrap_or(0);
        self.timer_hours.set(part(minutes / 60));
        self.timer_minutes.set(part(minutes % 60));
    }

    /// Reads the open task's subtasks and completion again after a subtask was
    /// added, checked or unchecked, and asks the page to fetch the list again.
    fn reload_subtasks(self) {
        let Some(task) = self.task.get_untracked() else {
            return;
        };
        spawn_local(async move {
            if let Ok(detail) = get_task_detail(task.clone()).await
                && self.task.get_untracked().as_deref() == Some(task.as_str())
            {
                self.subtasks.set(detail.subtasks);
                self.completed.set(detail.completed);
            }
            self.refresh.update(|n| *n += 1);
        });
    }

    /// Reads the open task's title again, but never over one the owner is changing.
    fn reload_title(self) {
        let Some(task) = self.task.get_untracked() else {
            return;
        };
        spawn_local(async move {
            let Ok(detail) = get_task_detail(task.clone()).await else {
                return;
            };
            let saving = self.queue.with_value(|queue| !queue.is_empty()) || self.busy.get_value();
            if self.task.get_untracked().as_deref() == Some(task.as_str())
                && !self.loading.get_untracked()
                && !saving
                && !self.title_dirty.get_untracked()
                && !self.title_bad.get_untracked()
            {
                self.title.set(detail.title);
            }
        });
    }

    /// True when the open task has subtasks that are not checked.
    fn has_open_subtasks(self) -> bool {
        self.subtasks
            .with_untracked(|items| items.iter().any(|item| !item.completed))
    }

    /// Queues a change for the open task. A waiting change of the same field is
    /// replaced by the newer one; other changes keep their order.
    fn save(self, kind: SaveKind) {
        let Some(task) = self.task.get_untracked() else {
            return;
        };
        let op = SaveOp { task, kind };
        self.queue.update_value(|queue| {
            let same_field = |a: &SaveKind, b: &SaveKind| match (a, b) {
                (SaveKind::Phase(x, _), SaveKind::Phase(y, _)) => x == y,
                (SaveKind::Actions(x, _), SaveKind::Actions(y, _)) => x == y,
                _ => {
                    std::mem::discriminant(a) == std::mem::discriminant(b)
                        && matches!(
                            a,
                            SaveKind::Title(_) | SaveKind::Description(_) | SaveKind::Dates(..)
                        )
                }
            };
            queue.retain(|waiting| waiting.task != op.task || !same_field(&waiting.kind, &op.kind));
            queue.push_back(op);
        });
        if !self.busy.get_value() {
            self.busy.set_value(true);
            spawn_local(self.drain());
        }
    }

    /// Works off the queue one change at a time, then asks the page to fetch the
    /// list again.
    async fn drain(self) {
        self.status.set(Status::Saving);
        let mut saved_any = false;
        while let Some(op) = self.queue.try_update_value(VecDeque::pop_front).flatten() {
            saved_any |= self.run(op).await;
        }
        self.busy.set_value(false);
        if saved_any {
            self.refresh.update(|n| *n += 1);
        }
    }

    /// Runs one change and shows its result. True when it was saved.
    async fn run(self, op: SaveOp) -> bool {
        let SaveOp { task, kind } = op;
        let is_description = matches!(kind, SaveKind::Description(_));
        // A tag change may make the task part of an event or not (EV001 phases).
        let is_tag = matches!(kind, SaveKind::AddTag(_) | SaveKind::RemoveTag(_));
        if kind == SaveKind::SaveAsTemplate {
            self.save_as_template(task).await;
            return false;
        }
        let (result, bad) = match kind {
            SaveKind::SaveAsTemplate => return false,
            SaveKind::Title(text) => (
                update_task_title(task.clone(), text).await,
                Some(self.title_bad),
            ),
            SaveKind::Description(text) => (
                update_task_description(task.clone(), text).await,
                Some(self.description_bad),
            ),
            SaveKind::Dates(due, start, repeat, remind) => (
                update_task_dates(
                    task.clone(),
                    due,
                    start,
                    Some(repeat.recur),
                    Some(repeat.n),
                    Some(repeat.unit),
                    Some(repeat.weekday),
                    Some(repeat.month),
                    Some(repeat.day),
                    Some(repeat.until),
                    Some(remind),
                )
                .await,
                Some(self.dates_bad),
            ),
            SaveKind::Actions(trigger, actions) => (
                save_task_actions(task.clone(), trigger.as_str().to_owned(), actions).await,
                Some(match trigger {
                    Trigger::Completed => self.actions_bad,
                    Trigger::TimerEnded => self.timer_actions_bad,
                }),
            ),
            SaveKind::StartTimer(minutes) => (
                start_timer(task.clone(), minutes).await,
                Some(self.timer_bad),
            ),
            SaveKind::StopTimer => (stop_timer(task.clone()).await, None),
            SaveKind::AddTag(name) => (
                add_task_tag(task.clone(), name)
                    .await
                    .map(|tags| self.tags_only(&task, tags)),
                None,
            ),
            SaveKind::RemoveTag(tag) => (
                remove_task_tag(task.clone(), tag)
                    .await
                    .map(|tags| self.tags_only(&task, tags)),
                None,
            ),
            SaveKind::Phase(event, phase) => {
                (set_task_event_phase(task.clone(), event, phase).await, None)
            }
        };
        match result {
            Ok(detail) => {
                if let Some(bad) = bad {
                    bad.set(false);
                }
                self.status.set(Status::Saved);
                if self.task.get_untracked().as_deref() == Some(task.as_str()) {
                    self.apply(detail);
                    if is_description {
                        self.leave_description_edit();
                    }
                    if is_tag {
                        self.reload_events(&task).await;
                    }
                }
                true
            }
            Err(e) => {
                if let Some(bad) = bad {
                    bad.set(true);
                }
                self.status.set(Status::Failed(error_code(&e)));
                false
            }
        }
    }

    /// Reads the task's events again after a tag change, so the phase selects match
    /// the events the task is now part of. A failed read keeps the old list.
    async fn reload_events(self, task: &str) {
        if let Ok(detail) = get_task_detail(task.to_owned()).await
            && self.task.get_untracked().as_deref() == Some(task)
            && !self.queue.with_value(|queue| {
                queue
                    .iter()
                    .any(|op| matches!(op.kind, SaveKind::Phase(..)))
            })
        {
            self.events.set(detail.events);
        }
    }

    /// Saves the task as a template and shows the result in the dialog when it still
    /// shows that task. The task itself does not change.
    async fn save_as_template(self, task: String) {
        let result = save_task_as_template(task.clone()).await;
        self.template_pending.set(false);
        if self.task.get_untracked().as_deref() != Some(task.as_str()) {
            return;
        }
        match result {
            Ok(_) => {
                self.status.set(Status::Idle);
                self.template_note.set(Some(Ok(())));
            }
            Err(e) => {
                self.status.set(Status::Idle);
                self.template_note.set(Some(Err(error_code(&e))));
            }
        }
    }

    /// Wraps the tags of a tag change as a detail that changes nothing else: the
    /// fields of the current dialog are kept.
    fn tags_only(self, task: &str, tags: Vec<TagView>) -> TaskDetail {
        TaskDetail {
            id: task.to_owned(),
            title: self.title.get_untracked(),
            description: Some(self.description.get_untracked()),
            due_date: Some(self.due.get_untracked()),
            start_date: Some(self.start.get_untracked()),
            remind_at: Some(self.remind.get_untracked()),
            tags,
            events: self.events.get_untracked(),
            completed: self.completed.get_untracked(),
            parent: self.parent.get_untracked(),
            subtasks: self.subtasks.get_untracked(),
            // Never shown from an answer: the lines are the owner's (see `apply`).
            actions: Vec::new(),
            timer_actions: Vec::new(),
            timer_minutes: None,
            recurrence: self.repeat.get_untracked().to_spec(),
        }
    }

    /// Shows what the server saved, but never over text the user is still
    /// changing or over a change that is waiting to be saved. The action lines stay as
    /// they are: one without a title is not stored yet.
    fn apply(self, detail: TaskDetail) {
        let waiting = |pick: fn(&SaveKind) -> bool| {
            self.queue
                .with_value(|queue| queue.iter().any(|op| pick(&op.kind)))
        };
        if !self.title_dirty.get_untracked()
            && !self.title_bad.get_untracked()
            && !waiting(|k| matches!(k, SaveKind::Title(_)))
        {
            self.title.set(detail.title);
        }
        if !self.description_dirty.get_untracked()
            && !self.description_bad.get_untracked()
            && !waiting(|k| matches!(k, SaveKind::Description(_)))
        {
            self.description.set(detail.description.unwrap_or_default());
        }
        if !self.dates_bad.get_untracked() && !waiting(|k| matches!(k, SaveKind::Dates(..))) {
            self.due.set(detail.due_date.unwrap_or_default());
            self.start.set(detail.start_date.unwrap_or_default());
            self.repeat
                .set(&RecurText::of_spec(detail.recurrence.as_ref()));
            self.remind.set(detail.remind_at.unwrap_or_default());
        }
        if !waiting(|k| matches!(k, SaveKind::AddTag(_) | SaveKind::RemoveTag(_))) {
            self.tags.set(detail.tags);
        }
        if !waiting(|k| matches!(k, SaveKind::Phase(..))) {
            self.events.set(detail.events);
        }
        self.parent.set(detail.parent);
        self.subtasks.set(detail.subtasks);
    }

    /// Shows the rendered description again after a save worked, unless the owner
    /// is back in the text area or another description change is waiting.
    fn leave_description_edit(self) {
        let waiting = self.queue.with_value(|queue| {
            queue
                .iter()
                .any(|op| matches!(op.kind, SaveKind::Description(_)))
        });
        if !waiting
            && !self.description_dirty.get_untracked()
            && !self.description_bad.get_untracked()
            && !self.description_focused.get_value()
        {
            self.description_editing.set(false);
        }
    }

    /// Switches the description to the text area and asks for focus there.
    fn edit_description(self) {
        self.description_editing.set(true);
        self.description_focus.set(true);
    }

    /// Called when the dialog has closed: forgets the task and asks the page to
    /// fetch the list again, so the list shows what is stored.
    pub fn closed(self) {
        self.task.set(None);
        self.refresh.update(|n| *n += 1);
    }
}

/// The text of the status line.
fn status_text(status: &Status) -> String {
    match status {
        Status::Idle => String::new(),
        Status::Saving => "Saving…".to_owned(),
        Status::Saved => "Saved".to_owned(),
        Status::Failed(code) => format!("Not saved: {}", task_error_message(code)),
    }
}

/// The detail dialog. `view` is the canonical value of the view being shown, used
/// for the completion call's redirect target; `today` is today's date. The Delete
/// button closes the dialog and hands the task's handle to `on_delete` (TK007).
#[component]
pub fn TaskDialog(
    state: DetailState,
    #[prop(into)] view: Signal<String>,
    #[prop(into)] today: Signal<String>,
    on_delete: Callback<String>,
) -> impl IntoView {
    let title_suggest = Suggest::new();
    let picker_open = RwSignal::new(false);
    let subtask_suggest = Suggest::new();
    let inner_open = Memo::new(move |_| {
        title_suggest.open.get() || picker_open.get() || subtask_suggest.open.get()
    });
    Effect::new(move |was_open: Option<bool>| {
        let now_open = state.open.get();
        if was_open == Some(true) && !now_open {
            state.closed();
        }
        now_open
    });
    // The page fetches its list again: an action may have changed the title (TK014).
    Effect::new(move |seen: Option<u32>| {
        let refresh = state.refresh.get();
        if seen.is_some_and(|seen| seen != refresh) {
            state.reload_title();
        }
        refresh
    });
    let title_ref = NodeRef::<html::Input>::new();
    Effect::new(move |_| {
        if !state.loading.get()
            && state.open.get()
            && state.load_error.get().is_none()
            && let Some(input) = title_ref.get()
        {
            let _ = input.focus();
        }
    });
    let description_ref = NodeRef::<html::Textarea>::new();
    Effect::new(move |_| {
        if state.description_focus.get()
            && let Some(area) = description_ref.get()
        {
            state.description_focus.set(false);
            let _ = area.focus();
            let end = area.value().encode_utf16().count();
            browser::set_caret(&area, u32::try_from(end).unwrap_or(u32::MAX));
        }
    });
    // The rendered block is shown for a stored description that is not being
    // edited; an empty description always shows the text area.
    let show_rendered = move || {
        !state.description_editing.get()
            && !state.description_bad.get()
            && !state.description.get().trim().is_empty()
    };
    let save_title = Callback::new(move |()| {
        if state.title_dirty.get_untracked() || state.title_bad.get_untracked() {
            state.title_dirty.set(false);
            state.save(SaveKind::Title(state.title.get_untracked()));
        }
    });
    let on_date = move |due: Option<String>, start: Option<String>| {
        if let Some(due) = due {
            state.due.set(due);
        }
        if let Some(start) = start {
            state.start.set(start);
        }
        state.save(SaveKind::Dates(
            state.due.get_untracked(),
            state.start.get_untracked(),
            state.repeat.get_untracked(),
            state.remind.get_untracked(),
        ));
    };
    let on_repeat = Callback::new(move |()| on_date(None, None));
    // Checks or unchecks the open task; `complete_subtasks` only after "Yes,
    // complete all" (TK009).
    let complete = move |checked: bool, complete_subtasks: bool| {
        let Some(task) = state.task.get_untracked() else {
            return;
        };
        state.completed.set(checked);
        state.status.set(Status::Saving);
        spawn_local(async move {
            let shown_due = state.due.get_untracked();
            let sent = set_task_completed(
                task.clone(),
                checked,
                view.get_untracked(),
                Some(shown_due),
                complete_subtasks.then_some(true),
            )
            .await;
            let actual = get_task_detail(task.clone()).await;
            if state.task.get_untracked().as_deref() != Some(task.as_str()) {
                return;
            }
            match actual {
                Ok(detail) => {
                    // Checking a recurring task moves it on: it stays unchecked
                    // and shows its next dates.
                    let moved_on = checked && !detail.completed && detail.recurrence.is_some();
                    if moved_on {
                        state.due.set(detail.due_date.clone().unwrap_or_default());
                        state
                            .start
                            .set(detail.start_date.clone().unwrap_or_default());
                    }
                    state.completed.set(detail.completed);
                    state.subtasks.set(detail.subtasks);
                    state
                        .status
                        .set(if detail.completed == checked || moved_on {
                            Status::Saved
                        } else {
                            let code = sent
                                .err()
                                .map_or_else(|| "server".to_owned(), |e| error_code(&e));
                            Status::Failed(code)
                        });
                }
                Err(e) => state.status.set(Status::Failed(error_code(&e))),
            }
            state.refresh.update(|n| *n += 1);
        });
    };
    let confirm = use_context::<SubtaskConfirm>();
    let on_complete = move |input: leptos::web_sys::HtmlInputElement| {
        let checked = input.checked();
        if checked
            && state.has_open_subtasks()
            && let Some(confirm) = confirm
        {
            input.set_checked(false);
            confirm.ask(Callback::new(move |()| complete(true, true)));
            return;
        }
        complete(checked, false);
    };
    let open_subtask = Callback::new(move |handle: String| state.show(handle));
    let subtasks_changed = Callback::new(move |()| state.reload_subtasks());
    let remove_tag = Callback::new(move |tag: TagView| state.save(SaveKind::RemoveTag(tag.id)));
    let add_tag = Callback::new(move |entry: Suggestion| {
        let name = match entry {
            Suggestion::Tag(tag) => tag.name,
            Suggestion::Create(name) => name,
        };
        state.save(SaveKind::AddTag(name));
    });
    view! {
        <Modal open=state.open label="Task details" inner_open=inner_open>
            <Show when=move || state.load_error.get().is_some()>
                <p class="error-banner" role="alert">
                    {move || task_error_message(&state.load_error.get().unwrap_or_default())}
                </p>
            </Show>
            <Show when=move || state.task.get().is_some() && state.load_error.get().is_none() && !state.loading.get()>
                <div class="detail-form">
                    {move || state.parent.get().map(|parent| {
                        let TaskRef { id, title } = parent;
                        let shown = title.clone();
                        view! {
                            <div class="detail-parent">
                                <button type="button" class="secondary back-button"
                                    on:click=move |_| state.show(id.clone())>
                                    "Back to "{title}
                                </button>
                                <p class="muted">"Subtask of "{shown}</p>
                            </div>
                        }
                    })}
                    <label for="detail-title">"Title"</label>
                    <TagTitleInput id="detail-title" list_id="detail-title-list"
                        value=state.title suggest=title_suggest node_ref=title_ref
                        invalid=state.title_bad
                        on_input=Callback::new(move |()| state.title_dirty.set(true))
                        on_blur=save_title on_enter=save_title/>
                    <label class="detail-done">
                        <input type="checkbox" prop:checked=move || state.completed.get()
                            on:change=move |ev| on_complete(event_target(&ev))/>
                        "Completed"
                    </label>
                    <div class="description-head">
                        <label for="detail-description" id="detail-description-label">"Description"</label>
                        <Show when=show_rendered>
                            <button type="button" class="secondary description-edit"
                                aria-label="Edit description"
                                on:click=move |_| state.edit_description()>"Edit"</button>
                        </Show>
                    </div>
                    <Show when=show_rendered fallback=move || view! {
                        <textarea id="detail-description" rows="5" maxlength="2000"
                            placeholder="Description (Markdown)" node_ref=description_ref
                            aria-invalid=move || state.description_bad.get().to_string()
                            prop:value=move || state.description.get()
                            on:focus=move |_| {
                                state.description_focused.set_value(true);
                                state.description_editing.set(true);
                            }
                            on:input=move |ev| {
                                state.description.set(event_target_value(&ev));
                                state.description_dirty.set(true);
                            }
                            on:blur=move |_| {
                                state.description_focused.set_value(false);
                                if state.description_dirty.get_untracked() || state.description_bad.get_untracked() {
                                    state.description_dirty.set(false);
                                    state.save(SaveKind::Description(state.description.get_untracked()));
                                } else {
                                    state.description_editing.set(false);
                                }
                            }></textarea>
                    }>
                        <div class="description-rendered" role="group"
                            aria-labelledby="detail-description-label"
                            on:click=move |ev| {
                                let on_link = event_target::<Element>(&ev)
                                    .closest("a")
                                    .ok()
                                    .flatten()
                                    .is_some();
                                if !on_link && !browser::text_selected() {
                                    state.edit_description();
                                }
                            }>
                            <Markdown source=Signal::derive(move || state.description.get())/>
                        </div>
                    </Show>
                    <Show when=move || state.parent.get().is_none()>
                        <SubtaskSection task=state.task items=state.subtasks view=view
                            suggest=subtask_suggest on_open=open_subtask
                            on_changed=subtasks_changed/>
                    </Show>
                    <div class="detail-dates">
                        // A subtask has no repeat rule (TK009): no Repeat section.
                        <Show when=move || state.parent.get().is_none() fallback=move || view! {
                            <DateField label="Due date" name="detail_due" value=state.due today=today
                                on_pick=Callback::new(move |d| on_date(Some(d), None))
                                remind=state.remind on_remind=on_repeat/>
                        }>
                            <DateField label="Due date" name="detail_due" value=state.due today=today
                                on_pick=Callback::new(move |d| on_date(Some(d), None))
                                repeat=state.repeat on_repeat=on_repeat
                                remind=state.remind on_remind=on_repeat/>
                        </Show>
                        <DateField label="Start date" name="detail_start" value=state.start today=today
                            on_pick=Callback::new(move |d| on_date(None, Some(d)))/>
                    </div>
                    <p class="field-error" role="alert" hidden=move || !state.dates_bad.get()>
                        "These dates were not saved."
                    </p>
                    <div class="detail-tags">
                        <span class="label">"Tags"</span>
                        <TagChips tags=state.tags id_prefix="detail" on_remove=remove_tag/>
                        <TagPicker list_id="detail-tag-list" input_id="detail-tag-input"
                            create=CreateEntry::Always on_pick=add_tag open=picker_open/>
                    </div>
                    <PhaseSelects state=state/>
                    <ActionsSection heading="When checked" id="detail-actions-heading"
                        day="the day you check the task" actions=state.actions invalid=state.actions_bad
                        on_change=Callback::new(move |()| {
                            state.save(SaveKind::Actions(Trigger::Completed, state.actions.to_field()));
                        })/>
                    <TimerControls task=state.task hours=state.timer_hours minutes=state.timer_minutes
                        invalid=state.timer_bad completed=state.completed
                        on_start=Callback::new(move |()| {
                            let (hours, minutes) = (state.timer_hours, state.timer_minutes);
                            state.save(SaveKind::StartTimer(minutes_field(
                                &hours.get_untracked(), &minutes.get_untracked())));
                        })
                        on_stop=Callback::new(move |()| state.save(SaveKind::StopTimer))/>
                    <ActionsSection heading="When the time is up" id="detail-timer-actions-heading"
                        day="the day the time is up" actions=state.timer_actions
                        invalid=state.timer_actions_bad
                        on_change=Callback::new(move |()| {
                            state.save(SaveKind::Actions(Trigger::TimerEnded, state.timer_actions.to_field()));
                        })/>
                    <div class="detail-actions">
                        <button type="button" class="secondary"
                            disabled=move || state.template_pending.get()
                            on:click=move |_| {
                                state.template_note.set(None);
                                state.template_pending.set(true);
                                state.save(SaveKind::SaveAsTemplate);
                            }>"Save as template"</button>
                        <button type="button" class="danger" on:click=move |_| {
                            if let Some(task) = state.task.get_untracked() {
                                state.open.set(false);
                                on_delete.run(task);
                            }
                        }>"Delete"</button>
                    </div>
                    {move || state.template_note.get().map(|note| match note {
                        Ok(()) => view! {
                            <p class="template-note" role="status">
                                "Saved as template. "
                                <a href="/templates">"Manage templates"</a>
                            </p>
                        }.into_any(),
                        Err(code) => view! {
                            <p class="field-error" role="alert">{task_error_message(&code)}</p>
                        }.into_any(),
                    })}
                </div>
            </Show>
            <p class="status-line" role="status" aria-live="polite">
                {move || status_text(&state.status.get())}
            </p>
        </Modal>
    }
}

/// One "Phase in <event name>" select per event the task is part of (EV001
/// phases). The event name is a text node in the label, never an attribute; the
/// select's id is built from the event handle. A change is shown at once and saved
/// through the queue (auto-save).
#[component]
fn PhaseSelects(state: DetailState) -> impl IntoView {
    view! {
        // Keyed by event (not by phase), so a change keeps the select and its focus.
        <For each=move || state.events.get()
            key=|event| (event.id.clone(), event.name.clone()) children=move |event| {
            let TaskEvent { id, name, phase } = event;
            let select_id = format!("detail-phase-{id}");
            let initial = Phase::parse(&phase).unwrap_or_default();
            let shown_id = id.clone();
            let shown = move || {
                state.events.with(|events| {
                    events
                        .iter()
                        .find(|e| e.id == shown_id)
                        .map_or_else(|| initial.as_str().to_owned(), |e| e.phase.clone())
                })
            };
            view! {
                <div class="detail-phase">
                    <label for=select_id.clone()>"Phase in "{name}</label>
                    <select id=select_id prop:value=shown on:change=move |ev| {
                        let value = event_target_value(&ev);
                        let Some(chosen) = Phase::parse(&value) else {
                            return;
                        };
                        state.events.update(|events| {
                            if let Some(e) = events.iter_mut().find(|e| e.id == id) {
                                e.phase = chosen.as_str().to_owned();
                            }
                        });
                        state.save(SaveKind::Phase(id.clone(), chosen.as_str().to_owned()));
                    }>
                        {Phase::ALL.into_iter().map(|p| view! {
                            <option value=p.as_str() selected=p == initial>{p.label()}</option>
                        }).collect_view()}
                    </select>
                </div>
            }
        }/>
    }
}
