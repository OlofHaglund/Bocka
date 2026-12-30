//! The Templates page `/templates` (TK008, EV002, `design/templates.md`): the left
//! pane and, in the right pane, the heading "Templates" and two sections, Task
//! templates and Event templates, each with a New button and the list. Every task
//! template has Edit, Delete and Create task; every event template has Edit,
//! Delete and Use. Delete asks for confirmation and has no undo. The layout is the
//! settings page's, with the mobile hamburger bar.
//!
//! Texts and names are user text and appear only as text nodes; a button that
//! names its template does so through `aria-labelledby` pointing at the element
//! that holds the text (ids built from the handle).

use leptos::{prelude::*, task::spawn_local};

use super::{
    browser,
    context_menu::{ContextMenu, MenuState, MenuTarget},
    deleting::{ConfirmDeleteView, Deleting},
    dialog::Modal,
    event_dialog::{EventDialog, EventDialogState},
    left_pane::{LeftPane, MenuButton, PANE_ID},
    pinning::{PinError, Pinning},
    sync_notice::SyncNotice,
    tag_chips::TypedText,
    tag_dialogs::{TagDialog, TagDialogState},
    template_dialogs::{EventTemplateDialog, TaskTemplateDialog},
    template_lines::TemplateLines,
    template_menu::{TemplateSavedBanner, TemplateSaving},
    view_dialog::{ViewDialog, ViewDialogState},
};
use crate::tasks::{
    api::{error_code, list_tasks},
    messages::task_error_message,
    tags::parse_title,
    template_api::{
        CreateTaskFromTemplate, EventTemplate, TaskTemplate, delete_template, list_templates,
    },
};

/// A template waiting for the delete confirmation: its handle and its text or name.
#[derive(Debug, Clone, PartialEq, Eq)]
struct DeleteTarget {
    /// The template's handle.
    id: String,
    /// The title or name, shown as a text node.
    name: String,
}

/// Most top-level task lines of an event template whose list is open at first.
const OPEN_LINES: usize = 5;

/// The length of an event template: "N days", "1 day", or "Any length" without one.
fn days(length: Option<i32>) -> String {
    match length {
        None => "Any length".to_owned(),
        Some(1) => "1 day".to_owned(),
        Some(n) => format!("{n} days"),
    }
}

/// `/templates`: the left pane next to the two sections, the edit dialogs, the
/// delete confirmation and the create-event dialog that Use opens.
#[component]
pub fn TemplatesPage() -> impl IntoView {
    let refresh = RwSignal::new(0u32);
    super::local::follow_other_tabs(refresh);
    let reload = RwSignal::new(0u32);
    let pane = Resource::new(move || refresh.get(), |_| list_tasks("today".to_owned()));
    let menu = MenuState::new();
    let deleting = Deleting::new(refresh);
    let pinning = Pinning::new(refresh);
    let saving = TemplateSaving::new();
    let templates = Resource::new(
        move || (reload.get(), saving.saved(), refresh.get()),
        |_| list_templates(),
    );
    let view_dialog = ViewDialogState::new(refresh);
    let tag_dialog = TagDialogState::new(refresh);
    let event_dialog = EventDialogState::new(refresh);
    let task_dialog_open = RwSignal::new(false);
    let editing_task = RwSignal::new(None::<TaskTemplate>);
    let template_dialog_open = RwSignal::new(false);
    let editing_event = RwSignal::new(None::<EventTemplate>);
    let confirm_open = RwSignal::new(false);
    let confirm = RwSignal::new(None::<DeleteTarget>);
    let create_task = ServerAction::<CreateTaskFromTemplate>::new();
    let menu_open = RwSignal::new(false);
    let js = browser::hydrated();
    // Today's date for the dialogs, copied from the pane's list in an effect, so
    // the dialogs (outside the Transition) never read the resource.
    let today = RwSignal::new(String::new());
    Effect::new(move |_| {
        if let Some(Ok(list)) = pane.get() {
            today.set(list.today);
        }
    });
    let saved = Callback::new(move |()| reload.update(|n| *n += 1));
    let ask_delete = Callback::new(move |target: DeleteTarget| {
        confirm.set(Some(target));
        confirm_open.set(true);
    });
    let lists = move || {
        templates.get().map(|result| match result {
            Ok(list) => view! {
                <TaskTemplateSection templates=list.tasks
                    on_new=Callback::new(move |()| {
                        editing_task.set(None);
                        task_dialog_open.set(true);
                    })
                    on_edit=Callback::new(move |t| {
                        editing_task.set(Some(t));
                        task_dialog_open.set(true);
                    })
                    on_delete=ask_delete
                    on_create=Callback::new(move |id: String| {
                        create_task.dispatch(CreateTaskFromTemplate {
                            template: id,
                            view: "all".to_owned(),
                        });
                    })
                    pending=create_task.pending()/>
                <EventTemplateSection templates=list.events
                    on_new=Callback::new(move |()| {
                        editing_event.set(None);
                        template_dialog_open.set(true);
                    })
                    on_edit=Callback::new(move |t| {
                        editing_event.set(Some(t));
                        template_dialog_open.set(true);
                    })
                    on_delete=ask_delete
                    on_use=Callback::new(move |id: String| event_dialog.create_from(id))/>
            }
            .into_any(),
            Err(e) => view! {
                <p class="error-banner" role="alert">{task_error_message(&error_code(&e))}</p>
            }
            .into_any(),
        })
    };
    view! {
        <div class="home-layout" data-js=move || js.get().then_some("")>
            <Transition fallback=|| view! { <nav id=PANE_ID class="left-pane" aria-label="Views"></nav> }>
                {move || pane.get().and_then(Result::ok).map(|list| view! {
                    <LeftPane current=None templates_page=true menu_open=menu_open pinned=list.pinned views=list.views
                        events=list.events tags=list.tags today=list.today
                        on_create_view=Callback::new(move |()| view_dialog.create())
                        on_create_event=Callback::new(move |()| event_dialog.create_from(String::new()))
                        on_menu=Callback::new(move |request| menu.open(request))/>
                })}
            </Transition>
            <div class="task-page settings-page templates-page">
                <div class="pane-bar"><MenuButton menu_open=menu_open/></div>
                <SyncNotice/>
                <h1>"Templates"</h1>
                <Transition fallback=|| view! { <p class="muted">"Loading templates…"</p> }>
                    {lists}
                </Transition>
            </div>
        </div>
        <TaskTemplateDialog open=task_dialog_open editing=editing_task today=today on_saved=saved/>
        <EventTemplateDialog open=template_dialog_open editing=editing_event on_saved=saved/>
        <ConfirmDeleteTemplate open=confirm_open target=confirm on_deleted=saved/>
        <ViewDialog state=view_dialog today=today/>
        <EventDialog state=event_dialog today=today/>
        <ContextMenu state=menu on_delete=Callback::new(move |target| deleting.request(target))
            on_pin=Callback::new(move |target| pinning.toggle(target))
            on_edit_view=Callback::new(move |view| view_dialog.edit(view))
            on_edit_event=Callback::new(move |event| event_dialog.edit(event))
            on_rename_tag=Callback::new(move |tag| tag_dialog.rename(tag))
            on_delete_tag=Callback::new(move |tag| tag_dialog.delete(tag))
            on_template=Callback::new(move |target| {
                if let MenuTarget::Event { id, .. } = target {
                    saving.save_event(id);
                }
            })/>
        <ConfirmDeleteView deleting=deleting current=Signal::derive(String::new)/>
        <TagDialog state=tag_dialog current=Signal::derive(String::new)/>
        <TemplateSavedBanner state=saving/>
        <PinError state=pinning/>
    }
}

/// Task templates: heading, New button and the list (text and summary, then Edit,
/// Delete and Create task). `pending` disables Create task while a create is in
/// flight.
#[component]
fn TaskTemplateSection(
    templates: Vec<TaskTemplate>,
    on_new: Callback<()>,
    on_edit: Callback<TaskTemplate>,
    on_delete: Callback<DeleteTarget>,
    on_create: Callback<String>,
    #[prop(into)] pending: Signal<bool>,
) -> impl IntoView {
    let empty = templates.is_empty();
    let rows = templates
        .into_iter()
        .map(|template| {
            let text_id = format!("tt-{}", template.id);
            let ids = |action: &str| format!("tt-{action}-{}", template.id);
            let (edit_id, delete_id, create_id) = (ids("edit"), ids("delete"), ids("create"));
            let label = |button: &str| format!("{button} {text_id}");
            let (edit_label, delete_label, create_label) =
                (label(&edit_id), label(&delete_id), label(&create_id));
            let target = DeleteTarget {
                id: template.id.clone(),
                name: parse_title(&template.text)
                    .map_or_else(|_| template.text.clone(), |parsed| parsed.title),
            };
            let id = template.id.clone();
            let summary = match template.subtasks.len() {
                0 => template.summary.clone(),
                n => {
                    let count = if n == 1 { "1 subtask".to_owned() } else { format!("{n} subtasks") };
                    [template.summary.as_str(), count.as_str()]
                        .into_iter()
                        .filter(|part| !part.is_empty())
                        .collect::<Vec<_>>()
                        .join(" · ")
                }
            };
            let text = template.text.clone();
            view! {
                <li class="template-item">
                    <span id=text_id class="template-text"><TypedText text=text/></span>
                    <span class="muted template-summary">{summary}</span>
                    <span class="template-actions">
                        <button type="button" id=edit_id class="secondary" aria-labelledby=edit_label
                            on:click=move |_| on_edit.run(template.clone())>"Edit"</button>
                        <button type="button" id=delete_id class="danger" aria-labelledby=delete_label
                            on:click=move |_| on_delete.run(target.clone())>"Delete"</button>
                        <button type="button" id=create_id class="secondary" aria-labelledby=create_label
                            disabled=move || pending.get()
                            on:click=move |_| on_create.run(id.clone())>"Create task"</button>
                    </span>
                </li>
            }
        })
        .collect_view();
    view! {
        <section aria-labelledby="task-templates-heading">
            <h2 id="task-templates-heading">"Task templates"</h2>
            <button type="button" class="secondary" on:click=move |_| on_new.run(())>
                "New task template"
            </button>
            {if empty {
                view! { <p class="muted">"No task templates yet."</p> }.into_any()
            } else {
                view! { <ul class="template-list">{rows}</ul> }.into_any()
            }}
        </section>
    }
}

/// Event templates: heading, New button and the list (name, length and number of
/// tasks, then Edit, Delete and Use). Under a template with task lines, its lines
/// grouped by phase ([`TemplateLines`], EV002 update) in a `<details>` with the
/// summary "N tasks" (top-level lines), open when there are at most
/// [`OPEN_LINES`] of them.
#[component]
fn EventTemplateSection(
    templates: Vec<EventTemplate>,
    on_new: Callback<()>,
    on_edit: Callback<EventTemplate>,
    on_delete: Callback<DeleteTarget>,
    on_use: Callback<String>,
) -> impl IntoView {
    let empty = templates.is_empty();
    let rows = templates
        .into_iter()
        .map(|template| {
            let name_id = format!("et-{}", template.id);
            let ids = |action: &str| format!("et-{action}-{}", template.id);
            let (edit_id, delete_id, use_id) = (ids("edit"), ids("delete"), ids("use"));
            let label = |button: &str| format!("{button} {name_id}");
            let (edit_label, delete_label, use_label) =
                (label(&edit_id), label(&delete_id), label(&use_id));
            let target = DeleteTarget {
                id: template.id.clone(),
                name: template.name.clone(),
            };
            let id = template.id.clone();
            let count = template.tasks.iter().filter(|line| !line.subtask).count();
            let summary = match count {
                0 => days(template.length_days),
                1 => format!("{} · 1 task", days(template.length_days)),
                n => format!("{} · {n} tasks", days(template.length_days)),
            };
            let name = template.name.clone();
            let lines = (!template.tasks.is_empty()).then(|| {
                let tasks = if count == 1 { "1 task".to_owned() } else { format!("{count} tasks") };
                view! {
                    <details class="template-lines" open=count <= OPEN_LINES>
                        <summary>{tasks}</summary>
                        <TemplateLines lines=template.tasks.clone()/>
                    </details>
                }
            });
            view! {
                <li class="template-item">
                    <span id=name_id class="template-text">{name}</span>
                    <span class="muted template-summary">{summary}</span>
                    <span class="template-actions">
                        <button type="button" id=edit_id class="secondary" aria-labelledby=edit_label
                            on:click=move |_| on_edit.run(template.clone())>"Edit"</button>
                        <button type="button" id=delete_id class="danger" aria-labelledby=delete_label
                            on:click=move |_| on_delete.run(target.clone())>"Delete"</button>
                        <button type="button" id=use_id class="secondary" aria-labelledby=use_label
                            on:click=move |_| on_use.run(id.clone())>"Use"</button>
                    </span>
                    {lines}
                </li>
            }
        })
        .collect_view();
    view! {
        <section aria-labelledby="event-templates-heading">
            <h2 id="event-templates-heading">"Event templates"</h2>
            <button type="button" class="secondary" on:click=move |_| on_new.run(())>
                "New event template"
            </button>
            {if empty {
                view! { <p class="muted">"No event templates yet."</p> }.into_any()
            } else {
                view! { <ul class="template-list">{rows}</ul> }.into_any()
            }}
        </section>
    }
}

/// The confirmation dialog "Delete template <name>?" with Delete and Cancel; there
/// is no undo. `on_deleted` runs after a successful delete.
#[component]
fn ConfirmDeleteTemplate(
    open: RwSignal<bool>,
    target: RwSignal<Option<DeleteTarget>>,
    on_deleted: Callback<()>,
) -> impl IntoView {
    let error = RwSignal::new(None::<String>);
    Effect::new(move |_| {
        if open.get() {
            error.set(None);
        }
    });
    let confirm = move |id: String| {
        spawn_local(async move {
            match delete_template(id).await {
                Ok(()) => {
                    open.set(false);
                    on_deleted.run(());
                }
                Err(e) => error.set(Some(error_code(&e))),
            }
        });
    };
    view! {
        <Modal open=open label="Delete template" inner_open=Signal::derive(|| false)>
            {move || target.get().map(|target| {
                let id = target.id.clone();
                view! {
                    <h2 class="confirm-text">{format!("Delete template {}?", target.name)}</h2>
                    {move || error.get().map(|code| view! {
                        <p class="error-banner" role="alert">{task_error_message(&code)}</p>
                    })}
                    <div class="confirm-actions">
                        <button type="button" class="danger"
                            on:click=move |_| confirm(id.clone())>"Delete"</button>
                        <button type="button" class="secondary"
                            on:click=move |_| open.set(false)>"Cancel"</button>
                    </div>
                }
            })}
        </Modal>
    }
}
