//! The "Choose tasks" dialog of the event template dialog (EV002,
//! `design/templates.md` "Templates page"): a filter field and the active tasks
//! with a checkbox each. Adding copies the text of the chosen tasks into new task
//! lines; the tasks themselves are not changed and stay unconnected to the
//! template.
//!
//! Task texts are user text and appear only as text nodes.

use leptos::{prelude::*, task::spawn_local};

use super::{dialog::Modal, tag_chips::TypedText};
use crate::tasks::{
    api::error_code,
    messages::task_error_message,
    template_api::{TaskChoice, list_task_choices},
};

/// The most tasks shown at once; the filter narrows the list.
const CHOICES_MAX: usize = 50;

/// The id of the filter field.
const FILTER_ID: &str = "task-choice-filter";

/// The dialog. `open` is set by the event template dialog; opening clears the
/// choice and reads the tasks. `room` is the number of task lines that can still
/// be added, subtasks included. `on_add` gets the chosen tasks with the texts (title
/// and `#tag` words) of their subtasks (TK015), in the order they were chosen. A chosen task stays chosen while the filter
/// hides it; the button shows how many are chosen.
#[component]
pub fn TaskChoiceDialog(
    open: RwSignal<bool>,
    #[prop(into)] room: Signal<usize>,
    on_add: Callback<Vec<TaskChoice>>,
) -> impl IntoView {
    let filter = RwSignal::new(String::new());
    let items = RwSignal::new(None::<Vec<TaskChoice>>);
    let chosen = RwSignal::new(Vec::<TaskChoice>::new());
    let error = RwSignal::new(None::<String>);
    Effect::new(move |_| {
        if !open.get() {
            return;
        }
        filter.set(String::new());
        items.set(None);
        chosen.set(Vec::new());
        error.set(None);
        spawn_local(async move {
            match list_task_choices().await {
                Ok(list) => items.set(Some(list)),
                Err(e) => {
                    items.set(Some(Vec::new()));
                    error.set(Some(error_code(&e)));
                }
            }
        });
    });
    let matches = move || {
        let needle = filter.get().trim().to_lowercase();
        items.with(|list| {
            list.as_ref().map(|list| {
                list.iter()
                    .filter(|item| needle.is_empty() || item.text.to_lowercase().contains(&needle))
                    .cloned()
                    .collect::<Vec<_>>()
            })
        })
    };
    let row = move |item: TaskChoice| {
        let id = item.id.clone();
        let text = item.text.clone();
        let subtasks = match item.subtasks.len() {
            0 => None,
            1 => Some(" · 1 subtask".to_owned()),
            n => Some(format!(" · {n} subtasks")),
        };
        view! {
            <label>
                <input type="checkbox"
                    prop:checked=move || chosen.with(|list| list.iter().any(|c| c.id == id))
                    on:change=move |ev| {
                        let on = event_target_checked(&ev);
                        chosen.update(|list| {
                            list.retain(|c| c.id != item.id);
                            if on {
                                list.push(item.clone());
                            }
                        });
                    }/>
                <span><TypedText text=text/><span class="muted">{subtasks}</span></span>
            </label>
        }
    };
    let count = move || chosen.with(Vec::len);
    // Each subtask takes a line too.
    let lines =
        move || chosen.with(|list| list.iter().map(|c| 1 + c.subtasks.len()).sum::<usize>());
    let too_many = move || lines() > room.get();
    let blocked = move || count() == 0 || too_many();
    let add = move |_| {
        open.set(false);
        on_add.run(chosen.get_untracked());
    };
    view! {
        <Modal open=open label="Choose tasks" inner_open=Signal::derive(|| false)>
            <h2>"Choose tasks"</h2>
            <label for=FILTER_ID>"Filter"</label>
            <input type="search" id=FILTER_ID autocomplete="off" autofocus=true
                prop:value=move || filter.get()
                on:input=move |ev| filter.set(event_target_value(&ev))/>
            {move || error.get().map(|code| view! {
                <p class="error-banner" role="alert">{task_error_message(&code)}</p>
            })}
            {move || match matches() {
                None => view! { <p class="muted">"Loading tasks…"</p> }.into_any(),
                Some(found) if found.is_empty() => {
                    view! { <p class="muted">"No task to choose."</p> }.into_any()
                }
                Some(found) => {
                    let total = found.len();
                    let more = (total > CHOICES_MAX).then(|| view! {
                        <p class="muted">
                            {format!("Showing {CHOICES_MAX} of {total}. Type to narrow the list.")}
                        </p>
                    });
                    let rows = found.into_iter().take(CHOICES_MAX).map(row).collect_view();
                    view! { <div class="task-choices">{rows}</div>{more} }.into_any()
                }
            }}
            <p class="muted" role="status">
                {move || too_many().then(|| format!("There is room for {} more lines. Each subtask takes a line too.", room.get()))}
            </p>
            <div class="confirm-actions">
                <button type="button" disabled=blocked
                    on:click=add>
                    {move || match count() {
                        0 => "Add".to_owned(),
                        n => format!("Add {n}"),
                    }}
                </button>
                <button type="button" class="secondary" on:click=move |_| open.set(false)>"Cancel"</button>
            </div>
        </Modal>
    }
}
