//! The modal pop-up shared by the task detail view and the create-view dialog
//! (`design/conventions.md`, "Dialogs and auto-save").
//!
//! A `<dialog>` opened with `showModal()`: focus moves into it, stays inside, and
//! returns to the control that opened it when it closes. It closes with Escape
//! (unless a pop-up list inside it is open and takes the key first), with the
//! close button, and by a click on the backdrop. Closing first removes focus from
//! the focused field, so a changed field is saved before the dialog goes away.
//! Whether it is open is not in the URL.

use leptos::{html, prelude::*, wasm_bindgen::JsCast, web_sys::Element};

use super::browser;

/// A modal dialog. `open` is set to true by the opener and to false by the dialog
/// itself, however it was closed. `label` is the accessible name. `inner_open`
/// tells whether a pop-up list inside is open: Escape then belongs to that list.
/// `children` is the content; it should render nothing until it has something to
/// show (the detail view is built after the task has loaded).
#[component]
pub fn Modal(
    open: RwSignal<bool>,
    label: &'static str,
    #[prop(into)] inner_open: Signal<bool>,
    children: Children,
) -> impl IntoView {
    let dialog_ref = NodeRef::<html::Dialog>::new();
    Effect::new(move |_| {
        let Some(dialog) = dialog_ref.get() else {
            return;
        };
        let dialog: &Element = dialog.unchecked_ref();
        if open.get() {
            browser::open_modal(dialog);
        } else {
            browser::close_modal(dialog);
        }
    });
    let request_close = move || {
        browser::blur_active();
        open.set(false);
    };
    view! {
        <dialog node_ref=dialog_ref class="modal" aria-label=label
            on:cancel=move |ev: leptos::ev::Event| {
                ev.prevent_default();
                if !inner_open.get_untracked() {
                    request_close();
                }
            }
            on:close=move |_| open.set(false)
            on:click=move |ev| {
                let target = event_target::<Element>(&ev);
                let is_backdrop = dialog_ref
                    .get_untracked()
                    .is_some_and(|d| *d.unchecked_ref::<Element>() == target);
                if is_backdrop {
                    request_close();
                }
            }>
            <div class="modal-body">
                <button type="button" class="modal-close secondary" aria-label="Close"
                    on:click=move |_| request_close()>"×"</button>
                {children()}
            </div>
        </dialog>
    }
}
