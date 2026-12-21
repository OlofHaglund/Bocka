//! Using and making templates from the pages (TK008, EV002, `design/templates.md`):
//! the templates button in the create form's title field with its one-click menu,
//! and the "Saved as template." banner of "Save as template" on an event.
//!
//! The menu follows the shared menu pattern ([`super::context_menu::MenuPopup`]:
//! arrow keys, Escape, a click outside). Template texts are user text and appear
//! only as text nodes; the menu entries carry only handles.

use std::time::Duration;

use leptos::{html, prelude::*, task::spawn_local, wasm_bindgen::JsCast, web_sys::Element};

use super::{browser, context_menu::MenuPopup, tag_chips::TypedText};
use crate::tasks::{
    api::error_code,
    messages::task_error_message,
    template_api::{CreateTaskFromTemplate, TaskTemplate, list_templates, save_event_as_template},
};

/// The id of the templates button, which gets focus back when the menu closes.
const TEMPLATE_BUTTON_ID: &str = "template-button";

/// The templates button (a document icon, "Create from template") inside the title
/// field, left of the calendar button. It opens a menu of the task templates, read
/// when it opens; choosing one creates the task at once through `action` (the
/// form action `create_task_from_template`, which redirects back to `view` with a
/// notice). With no templates the menu has one entry that links to `/templates`.
/// The button is disabled while a create from a template is in flight (TK008-A3).
#[component]
pub fn TemplateButton(action: ServerAction<CreateTaskFromTemplate>, view: String) -> impl IntoView {
    let open = RwSignal::new(false);
    let position = RwSignal::new((0, 0));
    let button_ref = NodeRef::<html::Button>::new();
    // Read each time the menu opens; a signal filled from an effect, so nothing
    // reads a resource outside a Suspense.
    let templates = RwSignal::new(None::<Vec<TaskTemplate>>);
    Effect::new(move |_| {
        if open.get() {
            spawn_local(async move {
                let list = list_templates()
                    .await
                    .map(|list| list.tasks)
                    .unwrap_or_default();
                if open.get_untracked() {
                    templates.set(Some(list));
                }
            });
        } else {
            templates.set(None);
        }
    });
    // Focus the first entry once the entries are there.
    Effect::new(move |_| {
        if open.get() && templates.get().is_some() {
            let (x, y) = position.get_untracked();
            browser::focus_menu(x, y);
        }
    });
    let close = Callback::new(move |restore: bool| {
        open.set(false);
        if restore {
            browser::focus_id(TEMPLATE_BUTTON_ID);
        }
    });
    let view = StoredValue::new(view);
    let entries = move || {
        let Some(list) = templates.get() else {
            return view! { <li role="none" class="muted menu-note">"Loading…"</li> }.into_any();
        };
        if list.is_empty() {
            return view! {
                <li role="none">
                    <a role="menuitem" href="/templates" on:click=move |_| open.set(false)>
                        "No templates. Manage templates"
                    </a>
                </li>
            }
            .into_any();
        }
        list.into_iter()
            .map(|template| {
                let id = template.id.clone();
                view! {
                    <li role="none">
                        <button type="button" role="menuitem" on:click=move |_| {
                            open.set(false);
                            action.dispatch(CreateTaskFromTemplate {
                                template: id.clone(),
                                view: view.get_value(),
                            });
                        }><TypedText text=template.text/></button>
                    </li>
                }
            })
            .collect_view()
            .into_any()
    };
    view! {
        <button type="button" id=TEMPLATE_BUTTON_ID class="icon-button template-button secondary"
            aria-label="Create from template" aria-haspopup="menu"
            aria-expanded=move || open.get().to_string() node_ref=button_ref
            disabled=move || action.pending().get()
            on:click=move |_| {
                if let Some(button) = button_ref.get_untracked() {
                    let element: &Element = button.unchecked_ref();
                    position.set((browser::anchor_x(element), browser::anchor_y(element)));
                }
                open.update(|o| *o = !*o);
            }>
            <svg viewBox="0 0 24 24" width="20" height="20" aria-hidden="true" focusable="false"
                fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round">
                <path d="M14 3H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V9z"/>
                <path d="M14 3v6h6M8 13h8M8 17h5"/>
            </svg>
        </button>
        {move || open.get().then(|| view! {
            <MenuPopup label="Task templates" on_close=close>{entries}</MenuPopup>
        })}
    }
}

/// How long the "Saved as template." banner stays.
const BANNER_SECS: u64 = 10;

/// The result of "Save as template" on an event, shown by
/// [`TemplateSavedBanner`]: `Ok` or the error code. `Copy`, like other page state.
#[derive(Clone, Copy)]
pub struct TemplateSaving {
    /// The banner, if any.
    banner: RwSignal<Option<Result<(), String>>>,
    /// Bumped after every successful save, so a list of templates can reload.
    saved: RwSignal<u32>,
}

impl TemplateSaving {
    /// Nothing shown.
    pub fn new() -> Self {
        Self {
            banner: RwSignal::new(None),
            saved: RwSignal::new(0),
        }
    }

    /// How many saves succeeded so far (tracked): a key for reloading a list.
    pub fn saved(self) -> u32 {
        self.saved.get()
    }

    /// Saves the event `handle` as a template (`save_event_as_template`) and shows
    /// the result.
    pub fn save_event(self, handle: String) {
        spawn_local(async move {
            let result = save_event_as_template(handle)
                .await
                .map(|_| ())
                .map_err(|e| error_code(&e));
            if result.is_ok() {
                self.saved.update(|n| *n += 1);
            }
            self.show(result);
        });
    }

    /// Shows a result and hides it after [`BANNER_SECS`] unless it was replaced.
    fn show(self, result: Result<(), String>) {
        self.banner.set(Some(result.clone()));
        set_timeout(
            move || {
                if self.banner.get_untracked().as_ref() == Some(&result) {
                    self.banner.set(None);
                }
            },
            Duration::from_secs(BANNER_SECS),
        );
    }
}

impl Default for TemplateSaving {
    fn default() -> Self {
        Self::new()
    }
}

/// "Saved as template." with a link to `/templates`, or the error text. Shares the
/// look of the undo banner.
#[component]
pub fn TemplateSavedBanner(state: TemplateSaving) -> impl IntoView {
    move || {
        state.banner.get().map(|result| match result {
            Ok(()) => view! {
                <p class="undo-banner template-banner" role="status">
                    "Saved as template."
                    <a href="/templates">"Manage templates"</a>
                </p>
            }
            .into_any(),
            Err(code) => view! {
                <p class="undo-banner template-banner failed" role="alert">
                    {task_error_message(&code)}
                </p>
            }
            .into_any(),
        })
    }
}
