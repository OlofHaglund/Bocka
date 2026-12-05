//! The rows of the task lists (TK002, TK003, TK004, TA002): checkbox, title
//! button, tags, repeat description and dates. Used for the active list and the completed area.

use leptos::{form::ActionForm, prelude::*};

use super::{
    context_menu::{MenuRequest, MenuTarget},
    date_picker::short_date,
};
use crate::tasks::api::{SetTaskCompleted, TagView, TaskView};

/// The rows of one list, keyed by the whole task. A row must never be reused for
/// another task: the browser keeps a clicked checkbox ticked, whatever the new
/// task's state is, so the next task would appear checked. Keying by the whole
/// task (not only its handle) also rebuilds a row whose title, dates or tags
/// changed. `view` is the canonical view value for the redirect, `open_task` opens
/// the detail view with a task handle.
#[component]
pub fn TaskRows(
    tasks: Vec<TaskView>,
    checked: bool,
    view: String,
    today: String,
    event_start: Option<String>,
    check: ServerAction<SetTaskCompleted>,
    open_task: Callback<String>,
    on_menu: Callback<MenuRequest>,
) -> impl IntoView {
    view! {
        <For each=move || tasks.clone() key=|task| task.clone() children=move |task| view! {
            <TaskRow task=task checked=checked view=view.clone() today=today.clone()
                event_start=event_start.clone() check=check open_task=open_task
                on_menu=on_menu/>
        }/>
    }
}

/// One task row: a checkbox (a small form that submits when it changes), the title
/// as a button that opens the detail view (outside the checkbox's label, so only
/// the checkbox ticks the task), and on the right the tags as links, the start date
/// in muted text if the task has not started yet, and the due date. The title is a
/// text node; the checkbox is named through `aria-labelledby` pointing at the
/// button, whose id is built from the task handle. The checkbox form also sends the
/// due date the row shows (`due_date`), which a recurring task needs to be
/// checked only once. A recurring task shows a repeat icon with a short
/// description built from its rule. `event_start` is set in an event view and
/// adds the marker for tasks that are not due before the start. An active row
/// (`checked` false) due before `today` (the owner's zone, from the list) is
/// overdue: its date gets the class `overdue` (red) and a visually hidden
/// " (overdue)" (`design/views.md`, TK002-A7).
#[component]
fn TaskRow(
    task: TaskView,
    checked: bool,
    view: String,
    today: String,
    event_start: Option<String>,
    check: ServerAction<SetTaskCompleted>,
    open_task: Callback<String>,
    on_menu: Callback<MenuRequest>,
) -> impl IntoView {
    let TaskView {
        id,
        title,
        due_date,
        start_date,
        remind_at,
        tags,
        recurrence,
    } = task;
    let shown_due = due_date.clone().unwrap_or_default();
    // In an event view: "No due date", or "Due after the event starts" when the
    // due date is on or after the start (fixed texts; nothing is moved).
    let event_marker = event_start.and_then(|start| match due_date.as_deref() {
        None => Some("No due date"),
        Some(due) if due >= start.as_str() => Some("Due after the event starts"),
        Some(_) => None,
    });
    let moved_on_today = checked && recurrence.is_some();
    let repeat_text = recurrence.and_then(|spec| spec.describe());
    let starts_later = start_date
        .filter(|start| start.as_str() > today.as_str())
        .map(|start| short_date(&start, &today));
    // Both are canonical `YYYY-MM-DD`, so text order is date order.
    let overdue = !checked
        && !today.is_empty()
        && due_date.as_deref().is_some_and(|due| due < today.as_str());
    let due_date = due_date.map(|due| short_date(&due, &today));
    // A recurring task checked today is in the active list and in the completed
    // area at once; the ids must differ.
    let title_id = if moved_on_today {
        format!("task-title-done-{id}")
    } else {
        format!("task-title-{id}")
    };
    let handle = id.clone();
    let (mouse_target, key_target) = (
        MenuTarget::Task { id: id.clone() },
        MenuTarget::Task { id: id.clone() },
    );
    view! {
        <li data-menu=""
            on:contextmenu=move |ev| on_menu.run(MenuRequest::from_mouse(&ev, mouse_target.clone()))>
            <ActionForm action=check attr:class="task-check">
                <input type="hidden" name="task" value=id/>
                <input type="hidden" name="completed" value=(!checked).to_string()/>
                <input type="hidden" name="view" value=view/>
                <input type="hidden" name="due_date" value=shown_due/>
                <input type="checkbox" checked=checked aria-labelledby=title_id.clone()
                    on:change=move |ev| {
                        if let Some(form) = event_target::<leptos::web_sys::HtmlInputElement>(&ev).form() {
                            let _ = form.request_submit();
                        }
                    }/>
                <button type="button" id=title_id class="task-title secondary"
                    on:click=move |_| open_task.run(handle.clone())
                    on:keydown=move |ev| {
                        if let Some(request) = MenuRequest::from_key(&ev, key_target.clone()) {
                            on_menu.run(request);
                        }
                    }>
                    {title}
                </button>
            </ActionForm>
            <span class="task-meta">
                <TaskTags tags=tags/>
                {starts_later.map(|s| view! { <span class="muted">"starts " {s}</span> })}
                {repeat_text.map(|text| view! {
                    <span class="task-repeat">
                        <svg viewBox="0 0 24 24" width="14" height="14" aria-hidden="true"
                            fill="none" stroke="currentColor" stroke-width="2"
                            stroke-linecap="round" stroke-linejoin="round">
                            <path d="M17 2l4 4-4 4"/>
                            <path d="M3 11V9a3 3 0 0 1 3-3h15"/>
                            <path d="M7 22l-4-4 4-4"/>
                            <path d="M21 13v2a3 3 0 0 1-3 3H3"/>
                        </svg>
                        <span class="task-repeat-text">{text}</span>
                    </span>
                })}
                {due_date.map(|d| if overdue {
                    view! {
                        <span class="task-due overdue">
                            {d}<span class="visually-hidden">" (overdue)"</span>
                        </span>
                    }.into_any()
                } else {
                    view! { <span class="task-due">{d}</span> }.into_any()
                })}
                {remind_at.map(|time| view! {
                    <span class="task-remind">
                        <svg viewBox="0 0 24 24" width="14" height="14" aria-hidden="true"
                            fill="none" stroke="currentColor" stroke-width="2"
                            stroke-linecap="round" stroke-linejoin="round">
                            <path d="M18 8a6 6 0 0 0-12 0c0 7-3 9-3 9h18s-3-2-3-9"/>
                            <path d="M13.7 21a2 2 0 0 1-3.4 0"/>
                        </svg>
                        <span class="visually-hidden">"Reminder at "</span>
                        <span class="task-remind-time">{time}</span>
                    </span>
                })}
                {event_marker.map(|m| view! { <span class="event-marker">{m}</span> })}
            </span>
        </li>
    }
}

/// The tags of a row as links to their views (`/?view=tag:<uuid>`, built from the
/// handle only); the name is the text node `#name`. Not inside the title button,
/// so a click on a tag does not open the detail view.
#[component]
fn TaskTags(tags: Vec<TagView>) -> impl IntoView {
    view! {
        <For each=move || tags.clone() key=|tag| tag.clone() children=|tag| {
            let href = format!("/?view=tag:{}", tag.id);
            let text = format!("#{}", tag.name);
            view! { <a class="task-tag" href=href>{text}</a> }
        }/>
    }
}
