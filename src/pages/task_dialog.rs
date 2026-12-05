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

use std::collections::VecDeque;

use leptos::{html, prelude::*, task::spawn_local};

use super::{
    date_picker::{DateField, RepeatState},
    dialog::Modal,
    tag_chips::TagChips,
    tag_suggest::{CreateEntry, Suggest, Suggestion, TagPicker, TagTitleInput},
};
use crate::tasks::{
    api::TagView,
    api::{
        TaskDetail, error_code, get_task_detail, set_task_completed, update_task_dates,
        update_task_description, update_task_title,
    },
    messages::task_error_message,
    recurrence::{RecurText, Rule, parse_fields},
    tag_api::{add_task_tag, remove_task_tag},
    template_api::save_task_as_template,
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
    /// The completion checkbox.
    completed: RwSignal<bool>,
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
            due: RwSignal::new(String::new()),
            start: RwSignal::new(String::new()),
            repeat: RepeatState::new(),
            remind: RwSignal::new(String::new()),
            tags: RwSignal::new(Vec::new()),
            completed: RwSignal::new(false),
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
    /// memory only: it is never put in the URL.
    pub fn show(self, handle: String) {
        self.task.set(Some(handle.clone()));
        self.load_error.set(None);
        self.loading.set(true);
        self.status.set(Status::Idle);
        self.title_dirty.set(false);
        self.description_dirty.set(false);
        self.title_bad.set(false);
        self.description_bad.set(false);
        self.dates_bad.set(false);
        self.template_note.set(None);
        self.template_pending.set(false);
        self.queue.update_value(VecDeque::clear);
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
        self.repeat.set(&repeat_text(detail.recurrence.as_ref()));
        self.remind.set(detail.remind_at.unwrap_or_default());
        self.tags.set(detail.tags);
        self.completed.set(detail.completed);
    }

    /// Queues a change for the open task. A waiting change of the same field is
    /// replaced by the newer one; other changes keep their order.
    fn save(self, kind: SaveKind) {
        let Some(task) = self.task.get_untracked() else {
            return;
        };
        let op = SaveOp { task, kind };
        self.queue.update_value(|queue| {
            let same_field = |a: &SaveKind, b: &SaveKind| {
                std::mem::discriminant(a) == std::mem::discriminant(b)
                    && matches!(
                        a,
                        SaveKind::Title(_) | SaveKind::Description(_) | SaveKind::Dates(..)
                    )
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
                    Some(remind),
                )
                .await,
                Some(self.dates_bad),
            ),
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
        };
        match result {
            Ok(detail) => {
                if let Some(bad) = bad {
                    bad.set(false);
                }
                self.status.set(Status::Saved);
                if self.task.get_untracked().as_deref() == Some(task.as_str()) {
                    self.apply(detail);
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
            completed: self.completed.get_untracked(),
            recurrence: parse_fields(&self.repeat.get_untracked().as_fields())
                .ok()
                .flatten()
                .map(Rule::to_spec),
        }
    }

    /// Shows what the server saved, but never over text the user is still
    /// changing or over a change that is waiting to be saved.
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
            self.repeat.set(&repeat_text(detail.recurrence.as_ref()));
            self.remind.set(detail.remind_at.unwrap_or_default());
        }
        if !waiting(|k| matches!(k, SaveKind::AddTag(_) | SaveKind::RemoveTag(_))) {
            self.tags.set(detail.tags);
        }
    }

    /// Called when the dialog has closed: forgets the task and asks the page to
    /// fetch the list again, so the list shows what is stored.
    pub fn closed(self) {
        self.task.set(None);
        self.refresh.update(|n| *n += 1);
    }
}

/// The picker fields of a stored rule (empty for none).
fn repeat_text(spec: Option<&crate::tasks::recurrence::RecurSpec>) -> RecurText {
    RecurText::of_rule(spec.and_then(Rule::from_spec))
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
    let inner_open = Memo::new(move |_| title_suggest.open.get() || picker_open.get());
    Effect::new(move |was_open: Option<bool>| {
        let now_open = state.open.get();
        if was_open == Some(true) && !now_open {
            state.closed();
        }
        now_open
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
    let on_complete = move |checked: bool| {
        let Some(task) = state.task.get_untracked() else {
            return;
        };
        state.completed.set(checked);
        state.status.set(Status::Saving);
        spawn_local(async move {
            let shown_due = state.due.get_untracked();
            let _ =
                set_task_completed(task.clone(), checked, view.get_untracked(), Some(shown_due))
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
                    state
                        .status
                        .set(if detail.completed == checked || moved_on {
                            Status::Saved
                        } else {
                            Status::Failed("server".to_owned())
                        });
                }
                Err(e) => state.status.set(Status::Failed(error_code(&e))),
            }
            state.refresh.update(|n| *n += 1);
        });
    };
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
                    <label for="detail-title">"Title"</label>
                    <TagTitleInput id="detail-title" list_id="detail-title-list"
                        value=state.title suggest=title_suggest node_ref=title_ref
                        invalid=state.title_bad
                        on_input=Callback::new(move |()| state.title_dirty.set(true))
                        on_blur=save_title on_enter=save_title/>
                    <label class="detail-done">
                        <input type="checkbox" prop:checked=move || state.completed.get()
                            on:change=move |ev| on_complete(event_target_checked(&ev))/>
                        "Completed"
                    </label>
                    <label for="detail-description">"Description"</label>
                    <textarea id="detail-description" rows="5" maxlength="2000"
                        aria-invalid=move || state.description_bad.get().to_string()
                        prop:value=move || state.description.get()
                        on:input=move |ev| {
                            state.description.set(event_target_value(&ev));
                            state.description_dirty.set(true);
                        }
                        on:blur=move |_| {
                            if state.description_dirty.get_untracked() || state.description_bad.get_untracked() {
                                state.description_dirty.set(false);
                                state.save(SaveKind::Description(state.description.get_untracked()));
                            }
                        }></textarea>
                    <div class="detail-dates">
                        <DateField label="Due date" name="detail_due" value=state.due today=today
                            on_pick=Callback::new(move |d| on_date(Some(d), None))
                            repeat=state.repeat on_repeat=on_repeat
                            remind=state.remind on_remind=on_repeat/>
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
