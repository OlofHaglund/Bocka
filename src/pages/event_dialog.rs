//! The create-event dialog (EV001, `design/events.md`): name, start date, end
//! date, tags (existing ones only, chosen like in the create-view dialog) and a
//! checklist of the active recurring tasks to pause during the event (none
//! selected by default), with a Create button. An event is created once, not
//! auto-saved. On success the page goes to `/?view=event:<id>`; on failure the
//! dialog shows the error next to the form and keeps the input.
//!
//! Task titles are user text and appear only as text nodes; the checklist is
//! fetched each time the dialog opens.

use leptos::{prelude::*, task::spawn_local};
use leptos_router::hooks::use_navigate;

use super::{
    date_picker::DateField,
    dialog::Modal,
    tag_chips::TagChips,
    tag_suggest::{CreateEntry, Suggestion, TagPicker},
};
use crate::tasks::{
    api::{TagView, error_code},
    event_api::{create_event, list_recurring_tasks},
    messages::task_error_message,
};

/// The create-event dialog. `open` is set by the pane's button. `today` is today's
/// date for the calendars.
#[component]
pub fn EventDialog(open: RwSignal<bool>, #[prop(into)] today: Signal<String>) -> impl IntoView {
    let navigate = use_navigate();
    let name = RwSignal::new(String::new());
    let start = RwSignal::new(String::new());
    let end = RwSignal::new(String::new());
    let tags = RwSignal::new(Vec::<TagView>::new());
    let paused = RwSignal::new(Vec::<String>::new());
    let error = RwSignal::new(None::<String>);
    let pending = RwSignal::new(false);
    let picker_open = RwSignal::new(false);
    // The checklist is read when the dialog opens (nothing while it is closed).
    let recurring = Resource::new(
        move || open.get(),
        |is_open| async move {
            if is_open {
                list_recurring_tasks().await.unwrap_or_default()
            } else {
                Vec::new()
            }
        },
    );
    let pick_tag = Callback::new(move |entry: Suggestion| {
        if let Suggestion::Tag(tag) = entry {
            tags.update(|list| {
                if !list.contains(&tag) {
                    list.push(tag);
                }
            });
        }
    });
    let remove_tag =
        Callback::new(move |tag: TagView| tags.update(|list| list.retain(|t| *t != tag)));
    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        if pending.get_untracked() {
            return;
        }
        pending.set(true);
        error.set(None);
        let handles = |ids: Vec<String>| ids.join(" ");
        let tag_handles = handles(tags.get_untracked().iter().map(|t| t.id.clone()).collect());
        let pause_handles = handles(paused.get_untracked());
        let navigate = navigate.clone();
        spawn_local(async move {
            let result = create_event(
                name.get_untracked(),
                start.get_untracked(),
                end.get_untracked(),
                tag_handles,
                pause_handles,
            )
            .await;
            pending.set(false);
            match result {
                Ok(event) => {
                    for field in [name, start, end] {
                        field.set(String::new());
                    }
                    tags.set(Vec::new());
                    paused.set(Vec::new());
                    open.set(false);
                    navigate(&format!("/?view=event:{}", event.id), Default::default());
                }
                Err(e) => error.set(Some(error_code(&e))),
            }
        });
    };
    let checklist = move || {
        recurring.get().map(|tasks| {
            if tasks.is_empty() {
                return view! { <p class="muted">"No recurring tasks."</p> }.into_any();
            }
            tasks
                .into_iter()
                .map(|task| {
                    let id = task.id.clone();
                    let toggled = task.id.clone();
                    view! {
                        <label>
                            <input type="checkbox"
                                prop:checked=move || paused.get().contains(&id)
                                on:change=move |ev| {
                                    let on = event_target_checked(&ev);
                                    paused.update(|list| {
                                        list.retain(|h| *h != toggled);
                                        if on {
                                            list.push(toggled.clone());
                                        }
                                    });
                                }/>
                            <span>{task.title}</span>
                            <span class="muted">{task.rule}</span>
                        </label>
                    }
                })
                .collect_view()
                .into_any()
        })
    };
    view! {
        <Modal open=open label="Create new Event" inner_open=picker_open>
            <form class="view-form" on:submit=submit>
                <h2>"Create new Event"</h2>
                <label for="event-name">"Name"</label>
                <input id="event-name" name="event_name" type="text" maxlength="50" autocomplete="off"
                    prop:value=move || name.get()
                    on:input=move |ev| name.set(event_target_value(&ev))/>
                <fieldset class="view-range">
                    <legend>"Dates"</legend>
                    <DateField label="Start" name="event_start" value=start today=today
                        on_pick=Callback::new(move |d| start.set(d))/>
                    <DateField label="End" name="event_end" value=end today=today
                        on_pick=Callback::new(move |d| end.set(d))/>
                </fieldset>
                <div class="detail-tags">
                    <span class="label">"Tags"</span>
                    <TagChips tags=tags id_prefix="event" on_remove=remove_tag/>
                    <TagPicker list_id="event-tag-list" input_id="event-tag-input"
                        create=CreateEntry::Never on_pick=pick_tag open=picker_open/>
                </div>
                <fieldset class="event-pauses">
                    <legend>"Pause recurring tasks during the event"</legend>
                    <Suspense fallback=|| view! { <p class="muted">"Loading…"</p> }>
                        {checklist}
                    </Suspense>
                </fieldset>
                <p class="error-banner" role="alert" hidden=move || error.get().is_none()>
                    {move || error.get().map(|code| task_error_message(&code))}
                </p>
                <button type="submit" disabled=move || pending.get()>"Create"</button>
            </form>
        </Modal>
    }
}
