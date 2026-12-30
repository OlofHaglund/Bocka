//! The "Completed tasks" section of the settings page (TK016, `design/task-model.md`
//! "Old completed tasks"): how long completed tasks are kept, and the tasks checked in
//! the last month with Uncheck and Delete (with Undo).
//!
//! Titles and tag names are text nodes.

use leptos::{prelude::*, task::spawn_local};

use super::date_picker::short_date;
use crate::tasks::{
    api::error_code,
    completed_api::{
        CompletedList, CompletedTask, LIST_MAX, list_completed, reopen_task, set_keep_completed,
    },
    delete_api::{delete_task, undo_delete_task},
    messages::task_error_message,
};

/// One task: its title, parent and tags, the day it was checked, and the two buttons.
fn task_line(
    task: CompletedTask,
    today: &str,
    on_reopen: Callback<String>,
    on_delete: Callback<String>,
    busy: RwSignal<bool>,
) -> impl IntoView + use<> {
    let tags = task
        .tags
        .into_iter()
        .map(|tag| view! { " "<span class="task-tag">{tag.name}</span> })
        .collect_view();
    let parent = task.parent.map(|p| format!(" in: {p}"));
    let day = format!(" {}", short_date(&task.completed_on, today));
    let (reopen, delete) = (task.id.clone(), task.id);
    view! {
        <li class="completed-task">
            <span class="completed-title">
                {task.title}
                <span class="muted">{parent}{tags}{day}</span>
            </span>
            <button type="button" class="secondary" disabled=move || busy.get()
                on:click=move |_| on_reopen.run(reopen.clone())>"Uncheck"</button>
            <button type="button" class="secondary danger" disabled=move || busy.get()
                on:click=move |_| on_delete.run(delete.clone())>"Delete"</button>
        </li>
    }
}

/// The section. `refresh` is the page's counter for its data, raised after a change.
#[component]
pub fn CompletedSection(refresh: RwSignal<u32>) -> impl IntoView {
    let list = Resource::new(move || refresh.get(), |_| list_completed());
    // Kept here, because the list is drawn again after every change, also of another device.
    let is_open = RwSignal::new(false);
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let note = RwSignal::new(None::<&'static str>);
    let undo = RwSignal::new(None::<String>);
    let run = move |work: std::pin::Pin<Box<dyn Future<Output = Result<(), ServerFnError>>>>| {
        if busy.get_untracked() {
            return;
        }
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            if let Err(e) = work.await {
                error.set(Some(error_code(&e)));
            }
            busy.set(false);
            refresh.update(|n| *n += 1);
        });
    };
    let on_reopen = Callback::new(move |id: String| {
        undo.set(None);
        run(Box::pin(reopen_task(id)));
    });
    let on_delete = Callback::new(move |id: String| {
        run(Box::pin(async move {
            undo.set(Some(delete_task(id).await?));
            Ok(())
        }));
    });
    let on_undo = move |_| {
        if let Some(token) = undo.get_untracked() {
            undo.set(None);
            run(Box::pin(undo_delete_task(token)));
        }
    };
    let set_keep = move |keep: String| {
        note.set(Some(if keep == "never" {
            "Completed tasks are kept until you delete them."
        } else {
            "Tasks checked more than a month ago are removed in 24 hours."
        }));
        run(Box::pin(set_keep_completed(keep)));
    };
    let content = move |found: CompletedList| {
        let keep = found.keep.clone();
        let heading = if keep == "never" {
            "All completed tasks"
        } else {
            "Completed in the last month"
        };
        let more = found.more.then(|| {
            view! { <p class="muted">{format!("Showing the {LIST_MAX} most recent.")}</p> }
        });
        let lines = if found.tasks.is_empty() {
            view! { <p>"No completed tasks."</p> }.into_any()
        } else {
            let today = found.today.clone();
            let rows = found
                .tasks
                .into_iter()
                .map(|task| task_line(task, &today, on_reopen, on_delete, busy))
                .collect_view();
            view! { <ul class="completed-tasks">{rows}</ul> }.into_any()
        };
        view! {
            <label for="keep-completed">"Keep completed tasks"</label>
            <select id="keep-completed" autocomplete="off" disabled=move || busy.get()
                on:change=move |ev| set_keep(event_target_value(&ev))>
                <option value="month" selected=keep == "month">"One month"</option>
                <option value="never" selected=keep == "never">"Never remove"</option>
            </select>
            <p class="muted">
                {if keep == "never" {
                    "Completed tasks are kept until you delete them."
                } else {
                    "Tasks you checked more than a month ago are removed for good. Download a backup first if you want to keep them."
                }}
            </p>
            <details class="completed-list" open=is_open.get_untracked()
                on:toggle=move |ev| {
                    let details: leptos::web_sys::Element = event_target(&ev);
                    is_open.set(details.has_attribute("open"));
                }>
                <summary>{heading}</summary>
                {more}
                {lines}
            </details>
        }
        .into_any()
    };
    view! {
        <section aria-labelledby="completed-heading">
            <h2 id="completed-heading">"Completed tasks"</h2>
            <p class="muted" role="status" hidden=move || note.get().is_none()>{move || note.get()}</p>
            <p class="undo-banner" role="status" hidden=move || undo.get().is_none()>
                "Task deleted. "
                <button type="button" class="secondary" on:click=on_undo>"Undo"</button>
            </p>
            {move || error.get().map(|code| view! {
                <p class="error-banner" role="alert">{task_error_message(&code)}</p>
            })}
            <Transition fallback=|| ()>
                {move || list.get().map(|result| match result {
                    Ok(found) => content(found),
                    Err(e) => view! {
                        <p class="error-banner" role="alert">{task_error_message(&error_code(&e))}</p>
                    }
                    .into_any(),
                })}
            </Transition>
        </section>
    }
}
