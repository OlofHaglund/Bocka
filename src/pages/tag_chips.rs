//! Removable tag chips of the detail view and the create forms (TA001), and typed
//! texts shown with their tags.

use leptos::prelude::*;

use crate::tasks::{api::TagView, tags::parse_title};

/// A row of chips with the tag names, each with a remove button. The chips are keyed by tag,
/// the name is a text node and the ids come from the tag handle plus `id_prefix`.
/// The remove button is named through `aria-labelledby` (its own text and the
/// chip's text), never through an attribute holding the name.
#[component]
pub fn TagChips(
    #[prop(into)] tags: Signal<Vec<TagView>>,
    id_prefix: &'static str,
    on_remove: Callback<TagView>,
) -> impl IntoView {
    view! {
        <ul class="chips" aria-label="Tags" hidden=move || tags.with(Vec::is_empty)>
            <For each=move || tags.get() key=|tag| tag.clone() children=move |tag| {
                let chip_id = format!("{id_prefix}-chip-{}", tag.id);
                let button_id = format!("{id_prefix}-remove-{}", tag.id);
                let labelled_by = format!("{button_id} {chip_id}");
                let text = tag.name.clone();
                view! {
                    <li class="chip">
                        <span id=chip_id>{text}</span>
                        <button type="button" id=button_id class="chip-remove secondary"
                            aria-labelledby=labelled_by
                            on:click=move |_| on_remove.run(tag.clone())>
                            <span aria-hidden="true">"×"</span>
                            <span class="visually-hidden">"Remove"</span>
                        </button>
                    </li>
                }
            }/>
        </ul>
    }
}

/// A text as typed in the create form (a template or a task to copy), shown as its
/// title followed by its tags without `#` (`design/tags.md`, "Showing tags"). A text
/// that breaks the title rules is shown as it is.
#[component]
pub fn TypedText(#[prop(into)] text: String) -> impl IntoView {
    let (title, tags) = match parse_title(&text) {
        Ok(parsed) => (parsed.title, parsed.tags),
        Err(_) => (text, Vec::new()),
    };
    let tags = tags
        .into_iter()
        .map(|name| view! { " "<span class="task-tag">{name}</span> })
        .collect_view();
    view! { {title}{tags} }
}
