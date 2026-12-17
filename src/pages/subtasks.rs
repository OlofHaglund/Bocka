//! The page side of subtasks (TK009, `design/subtasks.md`): the confirmation
//! "Are all subtasks done?" shown before a parent with open subtasks is checked
//! (from a row or from the detail view), and the Subtasks section of the detail
//! view (the list with checkboxes and titles, and the "Add subtask" field).
//!
//! The flag `complete_subtasks` is only ever sent after "Yes, complete all" was
//! chosen. Titles are text nodes only; element ids are built from handles.

use leptos::{prelude::*, task::spawn_local};

use super::{
    dialog::Modal,
    tag_suggest::{Suggest, TagTitleInput},
};
use crate::tasks::{
    api::{SubtaskItem, error_code, set_task_completed},
    messages::task_error_message,
    subtask_api::create_subtask,
};

/// The shared state of the confirmation dialog, provided as context by the home
/// page so the rows and the detail view can ask.
#[derive(Clone, Copy)]
pub struct SubtaskConfirm {
    /// Whether the dialog is open.
    open: RwSignal<bool>,
    /// What "Yes, complete all" does: check the parent with `complete_subtasks`.
    on_yes: StoredValue<Option<Callback<()>>>,
}

impl SubtaskConfirm {
    /// A closed dialog.
    pub fn new() -> Self {
        Self {
            open: RwSignal::new(false),
            on_yes: StoredValue::new(None),
        }
    }

    /// Asks "Are all subtasks done?"; `on_yes` runs only for "Yes, complete all".
    /// "No" (or closing) changes nothing.
    pub fn ask(self, on_yes: Callback<()>) {
        self.on_yes.set_value(Some(on_yes));
        self.open.set(true);
    }
}

impl Default for SubtaskConfirm {
    fn default() -> Self {
        Self::new()
    }
}

/// The confirmation dialog: "Are all subtasks done?" with "Yes, complete all" and
/// "No". Yes closes the dialog and runs the stored action; No and Escape only
/// close it, so the box stays unchecked.
#[component]
pub fn ConfirmSubtasks(state: SubtaskConfirm) -> impl IntoView {
    view! {
        <Modal open=state.open label="Complete subtasks" inner_open=Signal::derive(|| false)>
            <h2 class="confirm-text">"Are all subtasks done?"</h2>
            <div class="confirm-actions">
                <button type="button" on:click=move |_| {
                    state.open.set(false);
                    if let Some(action) = state.on_yes.try_update_value(Option::take).flatten() {
                        action.run(());
                    }
                }>"Yes, complete all"</button>
                <button type="button" class="secondary" on:click=move |_| {
                    state.on_yes.set_value(None);
                    state.open.set(false);
                }>"No"</button>
            </div>
        </Modal>
    }
}

/// The Subtasks section of the detail view of a task that is not a subtask: its
/// subtasks oldest first (a checkbox and the title as a button that opens the
/// subtask in the same dialog through `on_open`), and the "Add subtask" field with
/// `#tag` autocomplete (`suggest`). Enter creates the subtask, clears the field and
/// keeps the focus there. `task` is the parent's handle, `items` its subtasks, and
/// `view` the canonical view for the completion call. `on_changed` runs after a
/// subtask was added, checked or unchecked, so the dialog and the list reload.
#[component]
pub fn SubtaskSection(
    #[prop(into)] task: Signal<Option<String>>,
    items: RwSignal<Vec<SubtaskItem>>,
    #[prop(into)] view: Signal<String>,
    suggest: Suggest,
    on_open: Callback<String>,
    on_changed: Callback<()>,
) -> impl IntoView {
    let new_title = RwSignal::new(String::new());
    let error = RwSignal::new(None::<String>);
    let busy = StoredValue::new(false);
    let add = Callback::new(move |()| {
        let title = new_title.get_untracked();
        let Some(parent) = task.get_untracked() else {
            return;
        };
        if title.trim().is_empty() || busy.get_value() {
            return;
        }
        busy.set_value(true);
        spawn_local(async move {
            let result = create_subtask(parent.clone(), title).await;
            busy.set_value(false);
            if task.get_untracked().as_deref() != Some(parent.as_str()) {
                return;
            }
            match result {
                Ok(item) => {
                    error.set(None);
                    new_title.set(String::new());
                    items.update(|list| list.push(item));
                    on_changed.run(());
                }
                Err(e) => error.set(Some(error_code(&e))),
            }
        });
    });
    let toggle = move |id: String, checked: bool| {
        spawn_local(async move {
            let result = set_task_completed(id, checked, view.get_untracked(), None, None).await;
            if let Err(e) = result {
                error.set(Some(error_code(&e)));
            }
            on_changed.run(());
        });
    };
    view! {
        <section class="detail-subtasks" aria-labelledby="detail-subtasks-heading">
            <h3 id="detail-subtasks-heading" class="label">"Subtasks"</h3>
            <ul class="subtask-items">
                <For each=move || items.get() key=|item| item.clone() children=move |item| {
                    let SubtaskItem { id, title, completed, tags } = item;
                    let title_id = format!("subtask-title-{id}");
                    let (check_id, open_id) = (id.clone(), id);
                    let tags = tags
                        .into_iter()
                        .map(|tag| view! { <span class="task-tag">{format!("#{}", tag.name)}</span> })
                        .collect_view();
                    view! {
                        <li>
                            <input type="checkbox" prop:checked=completed
                                aria-labelledby=title_id.clone()
                                on:change=move |ev| toggle(check_id.clone(), event_target_checked(&ev))/>
                            <button type="button" id=title_id class="task-title secondary"
                                class:done=completed
                                on:click=move |_| on_open.run(open_id.clone())>{title}</button>
                            <span class="task-meta">{tags}</span>
                        </li>
                    }
                }/>
            </ul>
            <label class="visually-hidden" for="subtask-new">"Add subtask"</label>
            <TagTitleInput id="subtask-new" list_id="subtask-new-list" value=new_title
                suggest=suggest placeholder="+ Add subtask"
                on_input=Callback::new(move |()| error.set(None))
                on_enter=add/>
            {move || error.get().map(|code| view! {
                <p class="field-error" role="alert">{task_error_message(&code)}</p>
            })}
        </section>
    }
}
