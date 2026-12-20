//! The view dialog, for creating (VL002) and editing (VL005) a custom view: name, tags, a start date range and a due date
//! range, a rolling "date into the future" window, and Match all or Match any,
//! with a Create or Save button (no auto-save). After a create the page goes to
//! `/?view=custom:<id>`; after an edit it stays where it is and fetches again. On
//! failure the dialog shows the error next to the form and keeps the input.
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
    view_api::{create_view, get_view, update_view},
};

/// The state of a page's view dialog. `Copy`, like the other page state.
#[derive(Clone, Copy)]
pub struct ViewDialogState {
    /// Whether the dialog is open.
    open: RwSignal<bool>,
    /// The handle of the view being edited; `None` while creating.
    editing: RwSignal<Option<String>>,
    /// The page's counter that makes its list (or pane) fetch again.
    refresh: RwSignal<u32>,
}

impl ViewDialogState {
    /// A closed dialog. `refresh` is the page's refetch counter.
    pub fn new(refresh: RwSignal<u32>) -> Self {
        Self {
            open: RwSignal::new(false),
            editing: RwSignal::new(None),
            refresh,
        }
    }

    /// Opens it for a new view.
    pub fn create(self) {
        self.editing.set(None);
        self.open.set(true);
    }

    /// Opens it for the custom view `handle`.
    pub fn edit(self, handle: String) {
        self.editing.set(Some(handle));
        self.open.set(true);
    }
}

/// The view dialog. `state` is opened by the pane's button and by the context menu's
/// "Edit". `today` is today's date for the calendars. Input for a new view is kept
/// when the dialog is closed; an edit always starts from the stored view.
#[component]
pub fn ViewDialog(state: ViewDialogState, #[prop(into)] today: Signal<String>) -> impl IntoView {
    let ViewDialogState {
        open,
        editing,
        refresh,
    } = state;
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
    // The fields hold an edited view, not input for a new one.
    let filled = RwSignal::new(false);
    let clear = move || {
        name.set(String::new());
        tags.set(Vec::new());
        for field in [start_from, start_to, due_from, due_to, basis, days] {
            field.set(String::new());
        }
        mode.set("all".to_owned());
        filled.set(false);
    };
    Effect::new(move |_| {
        if !open.get() {
            return;
        }
        error.set(None);
        let Some(handle) = editing.get_untracked() else {
            pending.set(false);
            if filled.get_untracked() {
                clear();
            }
            return;
        };
        clear();
        filled.set(true);
        pending.set(true);
        spawn_local(async move {
            let result = get_view(handle.clone()).await;
            // Closed, or opened for something else, while it loaded.
            if !open.get_untracked() || editing.get_untracked().as_ref() != Some(&handle) {
                return;
            }
            match result {
                Ok(view) => {
                    name.set(view.name);
                    mode.set(view.match_mode);
                    tags.set(view.tags);
                    start_from.set(view.start_from);
                    start_to.set(view.start_to);
                    due_from.set(view.due_from);
                    due_to.set(view.due_to);
                    basis.set(view.window_basis);
                    days.set(view.window_days);
                    pending.set(false);
                }
                // Save stays disabled: there is nothing to save.
                Err(e) => error.set(Some(error_code(&e))),
            }
        });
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
        let handles = tags
            .get_untracked()
            .iter()
            .map(|t| t.id.clone())
            .collect::<Vec<_>>()
            .join(" ");
        let navigate = navigate.clone();
        spawn_local(async move {
            let edited = editing.get_untracked();
            let fields = (
                name.get_untracked(),
                mode.get_untracked(),
                handles,
                start_from.get_untracked(),
                start_to.get_untracked(),
                due_from.get_untracked(),
                due_to.get_untracked(),
                basis.get_untracked(),
                days.get_untracked(),
            );
            let (n, m, t, sf, st, df, dt, b, d) = fields;
            let result = match edited.clone() {
                Some(id) => update_view(id, n, m, t, sf, st, df, dt, b, d).await,
                None => create_view(n, m, t, sf, st, df, dt, b, d).await,
            };
            // Closed and opened for something else meanwhile: leave that alone.
            let same = editing.get_untracked() == edited;
            if same {
                pending.set(false);
            }
            match result {
                Ok(_) if edited.is_some() => {
                    if same {
                        open.set(false);
                    }
                    refresh.update(|n| *n += 1);
                }
                Ok(view) => {
                    if same {
                        clear();
                        open.set(false);
                    }
                    navigate(&format!("/?view=custom:{}", view.id), Default::default());
                }
                Err(e) if same => error.set(Some(error_code(&e))),
                Err(_) => {}
            }
        });
    };
    view! {
        <Modal open=open label="Custom view" inner_open=picker_open>
            <form class="view-form" on:submit=submit>
                <h2>{move || if editing.get().is_some() { "Edit View" } else { "Create new View" }}</h2>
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
                <button type="submit" disabled=move || pending.get()>
                    {move || if editing.get().is_some() { "Save" } else { "Create" }}
                </button>
            </form>
        </Modal>
    }
}
