//! Tag autocomplete (TA001, `design/tags.md`, "Listing and autocomplete"): the
//! suggestion list, the title field that completes `#word` tokens, and the "+"
//! select list of the detail view and the create-view dialog.
//!
//! The list asks `search_tags` at most every 150 ms and ignores answers that
//! arrive late. It is a `role="listbox"` of `role="option"` entries; Up and Down
//! move the highlight, Enter or Tab accept it, Escape closes the list and goes no
//! further. Entries are text nodes; element ids come from tag handles, never from
//! text. Nothing is written when a suggestion is chosen: the tag is created when
//! the task is saved (title) or by `add_task_tag` (select list).

use std::time::Duration;

use leptos::{ev, html, prelude::*, task::spawn_local, wasm_bindgen::JsCast, web_sys::Element};

use super::browser;
use crate::tasks::{
    api::TagView,
    tag_api::search_tags,
    tags::{active_token, complete_token, name_key, validate_tag_name},
};

/// How long the field waits after a keystroke before asking the server.
const DEBOUNCE: Duration = Duration::from_millis(150);

/// One entry of the suggestion list.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Suggestion {
    /// One of the user's tags.
    Tag(TagView),
    /// "Create new tag <name>": the name is a validated tag name.
    Create(String),
}

impl Suggestion {
    /// The element id of this entry inside the list `list_id`: built from the tag
    /// handle, never from text.
    fn dom_id(&self, list_id: &str) -> String {
        match self {
            Self::Tag(tag) => format!("{list_id}-opt-{}", tag.id),
            Self::Create(_) => format!("{list_id}-opt-new"),
        }
    }
}

/// When the list offers "Create new tag".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CreateEntry {
    /// Never: only existing tags can be chosen.
    Never,
    /// Only when no tag starts with the typed text (the title autocomplete).
    WhenNoMatch,
    /// As the last entry for any typed name that is not a tag yet (the "+" list).
    Always,
}

/// The state of one suggestion list. Copy, so closures can hold it.
#[derive(Clone, Copy)]
pub struct Suggest {
    /// The entries shown.
    pub entries: RwSignal<Vec<Suggestion>>,
    /// The highlighted entry.
    pub active: RwSignal<Option<Suggestion>>,
    /// Whether the list is shown.
    pub open: RwSignal<bool>,
    /// Counts requests; an answer for an older request is dropped.
    seq: StoredValue<u64>,
}

impl Suggest {
    /// A closed, empty list.
    pub fn new() -> Self {
        Self {
            entries: RwSignal::new(Vec::new()),
            active: RwSignal::new(None),
            open: RwSignal::new(false),
            seq: StoredValue::new(0),
        }
    }

    /// Closes the list and forgets the highlight; a pending request is dropped.
    pub fn close(&self) {
        self.seq.update_value(|n| *n += 1);
        self.open.set(false);
        self.active.set(None);
    }

    /// Asks the server for the tags starting with `prefix` (after the debounce
    /// delay, unless `now`) and shows them. `create` decides about the "Create new
    /// tag" entry. An answer that arrives after a newer request is ignored,
    /// and so is one whose form is gone (drawn anew after a create).
    pub fn request(&self, prefix: String, create: CreateEntry, now: bool) {
        self.seq.update_value(|n| *n += 1);
        let ticket = self.seq.get_value();
        let this = *self;
        let fetch = move || {
            if this.seq.try_get_value() != Some(ticket) {
                return;
            }
            spawn_local(async move {
                let found = search_tags(prefix.clone()).await.unwrap_or_default();
                if this.seq.try_get_value() != Some(ticket) {
                    return;
                }
                let entries = with_create_entry(found, &prefix, create);
                this.open.set(!entries.is_empty());
                this.active.set(None);
                this.entries.set(entries);
            });
        };
        if now {
            fetch();
        } else {
            set_timeout(fetch, DEBOUNCE);
        }
    }

    /// Moves the highlight by `delta` entries, wrapping around.
    fn step(&self, delta: i32) {
        let entries = self.entries.get_untracked();
        if entries.is_empty() {
            return;
        }
        let at = self
            .active
            .get_untracked()
            .and_then(|a| entries.iter().position(|e| *e == a));
        let len = entries.len() as i32;
        let next = match at {
            Some(i) => (i as i32 + delta).rem_euclid(len),
            None if delta > 0 => 0,
            None => len - 1,
        };
        self.active.set(entries.get(next as usize).cloned());
    }

    /// Handles a key in the field that owns the list. Returns `Some(entry)` when
    /// Enter or Tab accepted the highlighted entry (the event is then cancelled);
    /// Escape closes an open list and stops the event, so the dialog stays.
    pub fn on_key(&self, ev: &ev::KeyboardEvent) -> Option<Suggestion> {
        if !self.open.get_untracked() {
            return None;
        }
        match ev.key().as_str() {
            "ArrowDown" => {
                ev.prevent_default();
                self.step(1);
            }
            "ArrowUp" => {
                ev.prevent_default();
                self.step(-1);
            }
            "Escape" => {
                ev.prevent_default();
                ev.stop_propagation();
                self.close();
            }
            "Enter" | "Tab" => {
                if let Some(entry) = self.active.get_untracked() {
                    ev.prevent_default();
                    self.close();
                    return Some(entry);
                }
            }
            _ => {}
        }
        None
    }
}

impl Default for Suggest {
    fn default() -> Self {
        Self::new()
    }
}

/// The entries for the answer `found` to `prefix`, with the "Create new tag"
/// entry as `create` says. Only a name that can be a tag is offered for creation
/// (a half-typed `a/` is not).
fn with_create_entry(found: Vec<TagView>, prefix: &str, create: CreateEntry) -> Vec<Suggestion> {
    let typed = prefix.trim();
    // The tag-name rule itself (TA003: sub tags with `/` included).
    let valid = validate_tag_name(typed).is_ok_and(|name| name == typed);
    let exists = found.iter().any(|t| name_key(&t.name) == name_key(typed));
    let offer = valid
        && match create {
            CreateEntry::Never => false,
            CreateEntry::WhenNoMatch => found.is_empty(),
            CreateEntry::Always => !exists,
        };
    let mut entries: Vec<Suggestion> = found.into_iter().map(Suggestion::Tag).collect();
    if offer {
        entries.push(Suggestion::Create(typed.to_owned()));
    }
    entries
}

/// The listbox of a [`Suggest`]. `list_id` is a fixed id the field points to with
/// `aria-controls`. Choosing an entry with the mouse runs `on_pick`; the press is
/// handled on `mousedown` and its default is cancelled, so the field keeps focus.
#[component]
pub fn SuggestList(
    state: Suggest,
    list_id: &'static str,
    label: &'static str,
    on_pick: Callback<Suggestion>,
) -> impl IntoView {
    view! {
        <ul id=list_id class="suggest-list" role="listbox" aria-label=label
            hidden=move || !state.open.get()>
            <For each=move || state.entries.get() key=|entry| entry.clone() children=move |entry| {
                let dom_id = entry.dom_id(list_id);
                let selected = {
                    let entry = entry.clone();
                    move || state.active.get().as_ref() == Some(&entry)
                };
                let text = match &entry {
                    Suggestion::Tag(tag) => tag.name.clone(),
                    Suggestion::Create(name) => format!("Create new tag {name}"),
                };
                let is_selected = selected.clone();
                view! {
                    <li id=dom_id role="option" aria-selected=move || is_selected().to_string()
                        class:active=selected
                        on:mousedown=move |ev| {
                            ev.prevent_default();
                            state.close();
                            on_pick.run(entry.clone());
                        }>
                        {text}
                    </li>
                }
            }/>
        </ul>
    }
}

/// The id of the highlighted entry of `state` in the list `list_id`, for
/// `aria-activedescendant`.
fn active_descendant(state: Suggest, list_id: &'static str) -> Option<String> {
    state.active.get().map(|entry| entry.dom_id(list_id))
}

/// A single-line text field whose `#word` tokens are completed from the user's
/// tags. `value` is the text; the field writes to it on every keystroke. A chosen
/// suggestion replaces the token under the caret by `#` + the tag's name + a space.
/// `name` is the form field name (none: the field is not submitted); `required`
/// makes an empty field block a form submit. `on_input` runs after each change of
/// the text, `on_blur` when the field loses focus. `suggest` lets the owner see
/// whether the list is open; `on_enter` runs for Enter when the list took no part
/// (without it Enter keeps its default, which submits the create form).
#[component]
pub fn TagTitleInput(
    id: &'static str,
    list_id: &'static str,
    value: RwSignal<String>,
    suggest: Suggest,
    #[prop(optional)] name: &'static str,
    #[prop(optional)] placeholder: &'static str,
    #[prop(optional)] required: bool,
    #[prop(optional, into)] invalid: Signal<bool>,
    #[prop(optional)] autofocus: bool,
    #[prop(optional)] on_input: Option<Callback<()>>,
    #[prop(optional)] on_blur: Option<Callback<()>>,
    #[prop(optional)] on_enter: Option<Callback<()>>,
    #[prop(optional)] node_ref: NodeRef<html::Input>,
) -> impl IntoView {
    // Looks at the caret and opens or closes the list.
    let refresh = move |input: &Element| {
        let text = value.get_untracked();
        let caret = browser::caret(input) as usize;
        match active_token(&text, caret) {
            Some(token) => suggest.request(token.prefix, CreateEntry::WhenNoMatch, false),
            None => suggest.close(),
        }
    };
    // Replaces the token under the caret by the chosen entry's name.
    let accept = move |entry: Suggestion| {
        let name = match entry {
            Suggestion::Tag(tag) => tag.name,
            Suggestion::Create(name) => name,
        };
        let Some(input) = node_ref.get_untracked() else {
            return;
        };
        let input_element: &Element = input.unchecked_ref();
        let text = value.get_untracked();
        let caret = browser::caret(input_element) as usize;
        if let Some(token) = active_token(&text, caret) {
            let (new_text, new_caret) = complete_token(&text, &token, &name);
            input.set_value(&new_text);
            value.set(new_text);
            if let Some(on_input) = on_input {
                on_input.run(());
            }
            browser::set_caret(input_element, new_caret as u32);
        }
    };
    view! {
        <input id=id name=(!name.is_empty()).then_some(name) required=required
            type="text" role="combobox" autocomplete="off" maxlength="200"
            node_ref=node_ref
            placeholder=placeholder autofocus=autofocus
            aria-autocomplete="list" aria-controls=list_id
            aria-expanded=move || suggest.open.get().to_string()
            aria-activedescendant=move || active_descendant(suggest, list_id)
            aria-invalid=move || invalid.get().to_string()
            prop:value=move || value.get()
            on:input=move |ev| {
                value.set(event_target_value(&ev));
                if let Some(on_input) = on_input {
                    on_input.run(());
                }
                refresh(&event_target::<Element>(&ev));
            }
            on:keydown=move |ev| {
                if let Some(entry) = suggest.on_key(&ev) {
                    accept(entry);
                } else if ev.key() == "Enter"
                    && !ev.default_prevented()
                    && let Some(on_enter) = on_enter
                {
                    ev.prevent_default();
                    on_enter.run(());
                }
            }
            on:keyup=move |ev| {
                if matches!(ev.key().as_str(), "ArrowLeft" | "ArrowRight" | "Home" | "End") {
                    refresh(&event_target::<Element>(&ev));
                }
            }
            on:click=move |ev| refresh(&event_target::<Element>(&ev))
            on:blur=move |_| {
                suggest.close();
                if let Some(on_blur) = on_blur {
                    on_blur.run(());
                }
            }/>
        <SuggestList state=suggest list_id=list_id label="Tag suggestions"
            on_pick=Callback::new(move |entry| {
                accept(entry);
                if let Some(input) = node_ref.get_untracked() {
                    let _ = input.focus();
                }
            })/>
    }
}

/// The "+" button and its select list (TA001): opens a small field above a list of
/// the user's tags that filters as the user types. `on_pick` gets the chosen entry
/// (an existing tag, or a new name when `create` allows it; the text in the field
/// says which). `open` tells the
/// owner whether the list is open, so the dialog leaves Escape to it. `list_id`
/// and `input_id` are fixed ids.
#[component]
pub fn TagPicker(
    list_id: &'static str,
    input_id: &'static str,
    create: CreateEntry,
    on_pick: Callback<Suggestion>,
    open: RwSignal<bool>,
) -> impl IntoView {
    let suggest = Suggest::new();
    let typed = RwSignal::new(String::new());
    let input_ref = NodeRef::<html::Input>::new();
    let hint = match create {
        CreateEntry::Never => "Find a tag",
        _ => "Find or create a tag",
    };
    let close = move || {
        open.set(false);
        suggest.close();
        typed.set(String::new());
    };
    let ask = move |text: String, now: bool| {
        let name = text.trim().trim_start_matches('#').to_owned();
        suggest.request(name, create, now);
    };
    Effect::new(move |_| {
        if open.get()
            && let Some(input) = input_ref.get()
        {
            let _ = input.focus();
        }
    });
    view! {
        <span class="tag-picker">
            <button type="button" class="tag-add secondary" aria-label="Add tag"
                aria-haspopup="listbox" aria-expanded=move || open.get().to_string()
                on:mousedown=move |ev| ev.prevent_default()
                on:click=move |_| {
                    if open.get_untracked() {
                        close();
                    } else {
                        open.set(true);
                        ask(String::new(), true);
                    }
                }>"+"</button>
            <span class="tag-picker-popup" hidden=move || !open.get()>
                <input id=input_id type="text" role="combobox" autocomplete="off"
                    maxlength="31" placeholder=hint
                    node_ref=input_ref
                    aria-label=hint
                    aria-autocomplete="list" aria-controls=list_id
                    aria-expanded=move || suggest.open.get().to_string()
                    aria-activedescendant=move || active_descendant(suggest, list_id)
                    prop:value=move || typed.get()
                    on:input=move |ev| {
                        let text = event_target_value(&ev);
                        typed.set(text.clone());
                        ask(text, false);
                    }
                    on:keydown=move |ev| {
                        if let Some(entry) = suggest.on_key(&ev) {
                            close();
                            on_pick.run(entry);
                        } else if ev.key() == "Escape" && open.get_untracked() {
                            ev.prevent_default();
                            ev.stop_propagation();
                            close();
                        } else if ev.key() == "Enter" {
                            ev.prevent_default();
                        }
                    }
                    on:blur=move |_| close()/>
                <SuggestList state=suggest list_id=list_id label="Your tags"
                    on_pick=Callback::new(move |entry| {
                        close();
                        on_pick.run(entry);
                    })/>
            </span>
        </span>
    }
}
