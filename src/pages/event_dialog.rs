//! The create-event dialog (EV001, `design/events.md`): name, start date, end
//! date, tags (existing ones only, chosen like in the create-view dialog) and a
//! checklist of the active recurring tasks to pause during the event (none
//! selected by default), with a Create button. An event is created once, not
//! auto-saved. On success the page goes to `/?view=event:<id>`; on failure the
//! dialog shows the error next to the form and keeps the input.
//!
//! A **Template** select at the top (EV002, `design/templates.md`) lists the event
//! templates: choosing one fills the name, the tags and the paused tasks (only
//! those still in the checklist) and shows the template's task lines read-only;
//! picking a start date then sets the end date to start + length - 1. Every field
//! can still be changed; choosing "None" again clears what the template filled.
//! The chosen template's handle is sent with `create_event`, which creates the
//! lines' tasks.
//!
//! Task titles and template texts are user text and appear only as text nodes; the
//! checklist and the templates are fetched each time the dialog opens.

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
    phases::Phase,
    recurrence::add_days,
    template_api::{EventTemplate, list_templates},
    validation::parse_date,
};

/// The end date of an event of `length` days that starts on `start` (date text),
/// or `None` when the start is not a date or the end does not fit.
fn end_of(start: &str, length: i32) -> Option<String> {
    let start = parse_date(start).ok().flatten()?;
    add_days(start, i64::from(length) - 1).map(|d| d.to_string())
}

/// The due date of a template line in words, by its phase (EV001 phases): "N days
/// before the start", "On the start day", "N days after the start" (During),
/// "N days after the end" (After), or "No due date".
fn days_text(phase: &str, days: Option<i32>) -> String {
    let Some(n) = days else {
        return "No due date".to_owned();
    };
    let unit = if n == 1 { "day" } else { "days" };
    match Phase::parse(phase).unwrap_or_default() {
        Phase::Before if n == 0 => "On the start day".to_owned(),
        Phase::Before => format!("{n} {unit} before the start"),
        Phase::StartDay => "On the start day".to_owned(),
        Phase::During => format!("During, {n} {unit} after the start"),
        Phase::After if n == 0 => "The day after the end".to_owned(),
        Phase::After => format!("{} days after the end", n + 1),
    }
}

/// The create-event dialog. `open` is set by the pane's button. `today` is today's
/// date for the calendars. `template` is the chosen event template's handle (empty:
/// none); the Templates page's Use button sets it before opening the dialog.
#[component]
pub fn EventDialog(
    open: RwSignal<bool>,
    #[prop(into)] today: Signal<String>,
    #[prop(optional)] template: Option<RwSignal<String>>,
) -> impl IntoView {
    let navigate = use_navigate();
    let template = template.unwrap_or_else(|| RwSignal::new(String::new()));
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
    // The event templates, read each time the dialog opens; a signal filled from
    // an effect, so nothing reads a resource outside a Suspense (no SSR read).
    let templates = RwSignal::new(None::<Vec<EventTemplate>>);
    Effect::new(move |_| {
        if open.get() {
            spawn_local(async move {
                let list = list_templates()
                    .await
                    .map(|list| list.events)
                    .unwrap_or_default();
                if open.get_untracked() {
                    templates.set(Some(list));
                }
            });
        } else {
            templates.set(None);
        }
    });
    let chosen = Memo::new(move |_| {
        let id = template.get();
        templates
            .get()
            .and_then(|list| list.into_iter().find(|t| t.id == id))
    });
    // Fills the fields when a template is chosen; clears them when "None" is
    // chosen again. The effect's value is the template that was filled last.
    Effect::new(move |previous: Option<Option<EventTemplate>>| {
        let now = chosen.get();
        // Only while open and once both lists are there; until then nothing counts
        // as filled.
        let (Some(checklist), Some(_), true) = (recurring.get(), templates.get(), open.get())
        else {
            return previous.flatten();
        };
        let active: Vec<String> = checklist.into_iter().map(|t| t.id).collect();
        match &now {
            Some(t) if previous.as_ref().and_then(|p| p.as_ref()).map(|p| &p.id) != Some(&t.id) => {
                name.set(t.name.clone());
                tags.set(t.tags.clone());
                paused.set(
                    t.pauses
                        .iter()
                        .filter(|id| active.contains(id))
                        .cloned()
                        .collect(),
                );
                if let Some(end_date) = end_of(&start.get_untracked(), t.length_days) {
                    end.set(end_date);
                }
            }
            None if previous.as_ref().is_some_and(Option::is_some) => {
                name.set(String::new());
                tags.set(Vec::new());
                paused.set(Vec::new());
            }
            _ => {}
        }
        now
    });
    let pick_start = Callback::new(move |date: String| {
        if let Some(end_date) = chosen
            .get_untracked()
            .and_then(|t| end_of(&date, t.length_days))
        {
            end.set(end_date);
        }
        start.set(date);
    });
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
        let template_handle = chosen.get_untracked().map(|t| t.id);
        let navigate = navigate.clone();
        spawn_local(async move {
            let result = create_event(
                name.get_untracked(),
                start.get_untracked(),
                end.get_untracked(),
                tag_handles,
                pause_handles,
                template_handle,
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
                    template.set(String::new());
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
                <label for="event-template">"Template"</label>
                <select id="event-template" name="event_template" autocomplete="off"
                    on:change=move |ev| template.set(event_target_value(&ev))>
                    <option value="" prop:selected=move || template.get().is_empty()>"None"</option>
                    {move || templates.get().unwrap_or_default().into_iter().map(|t| {
                        let id = t.id.clone();
                        view! {
                            <option value=t.id prop:selected=move || template.get() == id>{t.name}</option>
                        }
                    }).collect_view()}
                </select>
                {move || chosen.get().filter(|t| !t.tasks.is_empty()).map(|t| view! {
                    <div class="template-lines">
                        <p class="muted">"These tasks will be created:"</p>
                        <ul>
                            {t.tasks.into_iter().map(|line| view! {
                                <li>{line.text}" "<span class="muted">{days_text(&line.phase, line.days_before)}</span></li>
                            }).collect_view()}
                        </ul>
                    </div>
                })}
                <label for="event-name">"Name"</label>
                <input id="event-name" name="event_name" type="text" maxlength="50" autocomplete="off"
                    prop:value=move || name.get()
                    on:input=move |ev| name.set(event_target_value(&ev))/>
                <fieldset class="view-range">
                    <legend>"Dates"</legend>
                    <DateField label="Start" name="event_start" value=start today=today
                        on_pick=pick_start/>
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
