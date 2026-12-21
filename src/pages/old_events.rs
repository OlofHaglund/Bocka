//! The "Old events" section of the settings page (EV005, `design/settings.md`): the
//! events that are hidden from the pane (EV004), each as a link with its dates, and
//! the button that removes them after a confirmation.
//!
//! The dialog keeps the events it was opened with and sends exactly their handles, so
//! nothing is removed that the owner didn't see. Names are text nodes.

use leptos::{prelude::*, task::spawn_local};

use super::{date_picker::short_date, dialog::Modal};
use crate::tasks::{
    api::{EventLink, error_code},
    event_api::{delete_old_events, list_old_events},
    messages::task_error_message,
};

/// "1 old event" or "3 old events".
fn count_text(count: usize) -> String {
    if count == 1 {
        "1 old event".to_owned()
    } else {
        format!("{count} old events")
    }
}

/// One hidden event: a link to its view, and its dates.
fn event_line(event: EventLink, today: &str) -> impl IntoView + use<> {
    let dates = format!(
        " {} – {}",
        short_date(&event.start_date, today),
        short_date(&event.end_date, today)
    );
    view! {
        <li>
            <a href=format!("/?view=event:{}", event.id)>{event.name}</a>
            <span class="muted">{dates}</span>
        </li>
    }
}

/// The section. `refresh` is the page's counter that makes the pane and this list
/// fetch again; `today` shortens the dates.
#[component]
pub fn OldEventsSection(
    refresh: RwSignal<u32>,
    #[prop(into)] today: Signal<String>,
) -> impl IntoView {
    let events = Resource::new(move || refresh.get(), |_| list_old_events());
    let asked = RwSignal::new(Vec::<EventLink>::new());
    let open = RwSignal::new(false);
    let pending = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let remove = move || {
        if pending.get_untracked() {
            return;
        }
        pending.set(true);
        error.set(None);
        let handles: Vec<String> = asked.get_untracked().into_iter().map(|e| e.id).collect();
        spawn_local(async move {
            match delete_old_events(handles.join(" ")).await {
                Ok(_) => open.set(false),
                Err(e) => error.set(Some(error_code(&e))),
            }
            pending.set(false);
            refresh.update(|n| *n += 1);
        });
    };
    let content = move |list: Vec<EventLink>| {
        if list.is_empty() {
            return view! { <p>"No old events are hidden."</p> }.into_any();
        }
        let today = today.get();
        let lines = list
            .iter()
            .map(|event| event_line(event.clone(), &today))
            .collect_view();
        view! {
            <p>"These events are over and all their tasks are done, so they are hidden from the left pane."</p>
            <ul class="old-events">{lines}</ul>
            <button type="button" class="secondary" on:click=move |_| {
                asked.set(list.clone());
                error.set(None);
                open.set(true);
            }>"Remove hidden events"</button>
        }
        .into_any()
    };
    view! {
        <section aria-labelledby="old-events-heading">
            <h2 id="old-events-heading">"Old events"</h2>
            <Transition fallback=|| ()>
                {move || events.get().map(|result| match result {
                    Ok(list) => content(list),
                    Err(e) => view! {
                        <p class="error-banner" role="alert">{task_error_message(&error_code(&e))}</p>
                    }
                    .into_any(),
                })}
            </Transition>
        </section>
        <Modal open=open label="Remove old events" inner_open=Signal::derive(|| false)>
            <h2 class="confirm-text">
                {move || format!("Remove {}?", count_text(asked.read().len()))}
            </h2>
            <p>"Their tasks are kept. This cannot be undone."</p>
            {move || error.get().map(|code| view! {
                <p class="error-banner" role="alert">{task_error_message(&code)}</p>
            })}
            <div class="confirm-actions">
                <button type="button" class="danger" disabled=move || pending.get()
                    on:click=move |_| remove()>"Remove"</button>
                <button type="button" class="secondary"
                    on:click=move |_| open.set(false)>"Cancel"</button>
            </div>
        </Modal>
    }
}
