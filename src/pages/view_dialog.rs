//! The create-view dialog (VL002): name, tags, a start date range and a due date
//! range, a rolling "date into the future" window, and Match all or Match any,
//! with a Create button. A view is created once, not auto-saved. On success the
//! page goes to `/?view=custom:<id>`; on failure the dialog shows the error next
//! to the form and keeps the input.
//!
//! Only existing tags can be chosen here: no tag is created.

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
    messages::task_error_message,
    view_api::create_view,
};

/// The create-view dialog. `open` is set by the pane's button. `today` is today's
/// date for the calendars.
#[component]
pub fn ViewDialog(open: RwSignal<bool>, #[prop(into)] today: Signal<String>) -> impl IntoView {
    let navigate = use_navigate();
    let name = RwSignal::new(String::new());
    let mode = RwSignal::new("all".to_owned());
    let tags = RwSignal::new(Vec::<TagView>::new());
    let start_from = RwSignal::new(String::new());
    let start_to = RwSignal::new(String::new());
    let due_from = RwSignal::new(String::new());
    let due_to = RwSignal::new(String::new());
    let basis = RwSignal::new(String::new());
    let days = RwSignal::new(String::new());
    let error = RwSignal::new(None::<String>);
    let pending = RwSignal::new(false);
    let picker_open = RwSignal::new(false);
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
        let handles = tags
            .get_untracked()
            .iter()
            .map(|t| t.id.clone())
            .collect::<Vec<_>>()
            .join(" ");
        let navigate = navigate.clone();
        spawn_local(async move {
            let result = create_view(
                name.get_untracked(),
                mode.get_untracked(),
                handles,
                start_from.get_untracked(),
                start_to.get_untracked(),
                due_from.get_untracked(),
                due_to.get_untracked(),
                basis.get_untracked(),
                days.get_untracked(),
            )
            .await;
            pending.set(false);
            match result {
                Ok(view) => {
                    name.set(String::new());
                    tags.set(Vec::new());
                    for field in [start_from, start_to, due_from, due_to, basis, days] {
                        field.set(String::new());
                    }
                    mode.set("all".to_owned());
                    open.set(false);
                    navigate(&format!("/?view=custom:{}", view.id), Default::default());
                }
                Err(e) => error.set(Some(error_code(&e))),
            }
        });
    };
    view! {
        <Modal open=open label="Create new View" inner_open=picker_open>
            <form class="view-form" on:submit=submit>
                <h2>"Create new View"</h2>
                <label for="view-name">"Name"</label>
                <input id="view-name" name="view_name" type="text" maxlength="50" autocomplete="off"
                    prop:value=move || name.get()
                    on:input=move |ev| name.set(event_target_value(&ev))/>
                <div class="detail-tags">
                    <span class="label">"Tags"</span>
                    <TagChips tags=tags id_prefix="view" on_remove=remove_tag/>
                    <TagPicker list_id="view-tag-list" input_id="view-tag-input"
                        create=CreateEntry::Never on_pick=pick_tag open=picker_open/>
                </div>
                <fieldset class="view-range">
                    <legend>"Start date"</legend>
                    <DateField label="From" name="view_start_from" value=start_from today=today
                        on_pick=Callback::new(move |d| start_from.set(d))/>
                    <DateField label="To" name="view_start_to" value=start_to today=today
                        on_pick=Callback::new(move |d| start_to.set(d))/>
                </fieldset>
                <fieldset class="view-range">
                    <legend>"Due date"</legend>
                    <DateField label="From" name="view_due_from" value=due_from today=today
                        on_pick=Callback::new(move |d| due_from.set(d))/>
                    <DateField label="To" name="view_due_to" value=due_to today=today
                        on_pick=Callback::new(move |d| due_to.set(d))/>
                </fieldset>
                <fieldset class="view-window">
                    <legend>"Date into the future"</legend>
                    <label for="view-window-basis">"Date"</label>
                    <select id="view-window-basis" name="window_basis"
                        prop:value=move || basis.get()
                        on:change=move |ev| basis.set(event_target_value(&ev))>
                        <option value="">"Not used"</option>
                        <option value="due">"Due date"</option>
                        <option value="start">"Start date"</option>
                    </select>
                    <label for="view-window-days">"Days from today"</label>
                    <input id="view-window-days" name="window_days" type="text" inputmode="numeric"
                        maxlength="5" autocomplete="off"
                        prop:value=move || days.get()
                        on:input=move |ev| days.set(event_target_value(&ev))/>
                </fieldset>
                <fieldset class="view-mode">
                    <legend>"Conditions"</legend>
                    <label>
                        <input type="radio" name="match_mode" value="all"
                            prop:checked=move || mode.get() == "all"
                            on:change=move |_| mode.set("all".to_owned())/>
                        "Match all"
                    </label>
                    <label>
                        <input type="radio" name="match_mode" value="any"
                            prop:checked=move || mode.get() == "any"
                            on:change=move |_| mode.set("any".to_owned())/>
                        "Match any"
                    </label>
                </fieldset>
                <p class="error-banner" role="alert" hidden=move || error.get().is_none()>
                    {move || error.get().map(|code| task_error_message(&code))}
                </p>
                <button type="submit" disabled=move || pending.get()>"Create"</button>
            </form>
        </Modal>
    }
}
