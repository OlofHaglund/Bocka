//! The home page `/`: left pane (VL001), create form (TK001), the active tasks of
//! the current view (TK002), the tasks completed today (TK003), and the
//! dialogs: the task detail view (TK004), the create-view dialog (VL002) and the
//! create-event dialog (EV001), plus the context menu, the undo banner and the
//! confirmation dialog of deleting (TK007, VL003).
//!
//! The current view is `?view=today|tomorrow|all|tag:<uuid>|custom:<uuid>|event:<uuid>`.
//! Everything user-written (titles, tag and view names) is rendered as a plain text
//! node only, never in an attribute, so markup is escaped. The only identifiers in
//! the HTML are random handles: a task's in the hidden field of its checkbox form
//! (and in an element id), tag and view handles in their links.

use leptos::{form::ActionForm, prelude::*};
use leptos_router::hooks::use_query_map;

use super::{
    context_menu::{ContextMenu, MenuRequest, MenuState},
    date_picker::{DateField, RepeatState, next_day, short_date},
    deleting::{ConfirmDeleteView, Deleting, UndoBanner},
    event_dialog::EventDialog,
    left_pane::LeftPane,
    reminders::ReminderPopup,
    tag_chips::TagChips,
    tag_suggest::{Suggest, TagTitleInput},
    task_dialog::{DetailState, TaskDialog},
    task_rows::TaskRows,
    view_dialog::ViewDialog,
};
use crate::auth::messages::{error_message, notice_message};
use crate::tasks::{
    api::{CreateTask, Prefill, SetTaskCompleted, TagView, TaskList, list_tasks},
    messages::task_error_message,
    recurrence::RecurText,
    views::View,
};

/// What the user has typed in the create form, kept outside the form so that it
/// survives the form being redrawn after a failed create or a list reload.
#[derive(Clone, Copy)]
struct Draft {
    /// The title text.
    title: RwSignal<String>,
    /// The due date the user chose; `None` means "use the view's default".
    due: RwSignal<Option<String>>,
    /// The start date the user chose; `None` means "use the view's default".
    start: RwSignal<Option<String>>,
    /// Handles of prefilled tags the user removed from the form.
    removed_tags: RwSignal<Vec<String>>,
    /// The repeat setting the user chose.
    repeat: RepeatState,
    /// The reminder time `HH:MM`, empty for none.
    remind: RwSignal<String>,
}

impl Draft {
    /// An empty draft.
    fn new() -> Self {
        Self {
            title: RwSignal::new(String::new()),
            due: RwSignal::new(None),
            start: RwSignal::new(None),
            removed_tags: RwSignal::new(Vec::new()),
            repeat: RepeatState::new(),
            remind: RwSignal::new(String::new()),
        }
    }

    /// Forgets everything except the title (used when the view changes).
    fn reset_dates_and_tags(&self) {
        self.due.set(None);
        self.start.set(None);
        self.removed_tags.set(Vec::new());
        self.repeat.set(&RecurText::default());
        self.remind.set(String::new());
    }
}

/// `/`: no header (`design/Home-Screen.md`); the left pane, and the right pane with
/// the notice and error banners, the create form and the lists of the view.
#[component]
pub fn HomePage() -> impl IntoView {
    let create = ServerAction::<CreateTask>::new();
    let check = ServerAction::<SetTaskCompleted>::new();
    let query = use_query_map();
    let view = Memo::new(move |_| View::parse(&query.read().get("view").unwrap_or_default()));
    // Bumped when the browser wrote a new `tz` cookie, or when a dialog saved
    // something: the list is fetched again.
    let zone_synced = RwSignal::new(0u32);
    let refresh = RwSignal::new(0u32);
    let tasks = Resource::new(
        move || {
            (
                view.get(),
                create.version().get(),
                check.version().get(),
                zone_synced.get(),
                refresh.get(),
            )
        },
        |(view, ..)| list_tasks(view.to_value()),
    );
    let today = RwSignal::new(String::new());
    let shown_view = RwSignal::new("today".to_owned());
    Effect::new(move |_| {
        if let Some(Ok(list)) = tasks.get() {
            today.set(list.today.clone());
            shown_view.set(list.view);
        }
    });
    let draft = Draft::new();
    let detail = DetailState::new(refresh);
    let view_dialog_open = RwSignal::new(false);
    let event_dialog_open = RwSignal::new(false);
    // Hydrated only: the zone cookie (GAP-42), and an empty form after a create
    // that did not end in an error.
    #[cfg(feature = "hydrate")]
    Effect::new(move |_| {
        if super::browser::sync_time_zone() {
            zone_synced.update(|n| *n += 1);
        }
    });
    Effect::new(move |_| {
        let _ = create.version().get();
        if query.read_untracked().get("error").is_none() {
            draft.title.set(String::new());
            draft.reset_dates_and_tags();
        }
    });
    Effect::new(move |previous: Option<View>| {
        let now = view.get();
        if previous.is_some_and(|p| p != now) {
            draft.reset_dates_and_tags();
        }
        now
    });
    let menu = MenuState::new();
    let deleting = Deleting::new(refresh);
    let on_menu = Callback::new(move |request: MenuRequest| menu.open(request));
    let open_task = Callback::new(move |handle: String| detail.show(handle));
    let open_view_dialog = Callback::new(move |()| view_dialog_open.set(true));
    let open_event_dialog = Callback::new(move |()| event_dialog_open.set(true));
    view! {
        <div class="home-layout">
            <Transition fallback=|| view! { <p class="muted">"Loading tasks…"</p> }>
                {move || tasks.get().map(|result| match result {
                    Ok(list) => view! {
                        <LeftPane current=Some(View::parse(&list.view))
                            views=list.views.clone() events=list.events.clone()
                            tags=list.tags.clone() today=list.today.clone()
                            on_create_view=open_view_dialog
                            on_create_event=open_event_dialog on_menu=on_menu/>
                        <section class="task-page">
                            <ReminderPopup open_task=open_task/>
                            {move || query.read().get("notice").and_then(|code| notice_message(&code)).map(|text| view! {
                                <p class="notice-banner" role="status">{text}</p>
                            })}
                            {move || query.read().get("error").map(|code| view! {
                                <p class="error-banner" role="alert">{task_error_message(&code)}</p>
                            })}
                            <TaskLists list=list create=create check=check
                                draft=draft open_task=open_task on_menu=on_menu/>
                        </section>
                    }.into_any(),
                    Err(_) => view! {
                        <section class="task-page">
                            <p class="error-banner" role="alert">{error_message("server")}</p>
                        </section>
                    }.into_any(),
                })}
            </Transition>
        </div>
        <TaskDialog state=detail view=shown_view today=today
            on_delete=Callback::new(move |task: String| deleting.delete_task(task))/>
        <ViewDialog open=view_dialog_open today=today/>
        <EventDialog open=event_dialog_open today=today/>
        <ContextMenu state=menu on_delete=Callback::new(move |target| deleting.request(target))/>
        <ConfirmDeleteView deleting=deleting current=shown_view/>
        <UndoBanner deleting=deleting/>
    }
}

/// The create form, the active tasks and the completed-today area of one view.
#[component]
fn TaskLists(
    list: TaskList,
    create: ServerAction<CreateTask>,
    check: ServerAction<SetTaskCompleted>,
    draft: Draft,
    open_task: Callback<String>,
    on_menu: Callback<MenuRequest>,
) -> impl IntoView {
    let TaskList {
        today,
        view,
        active,
        completed,
        prefill,
        event,
        ..
    } = list;
    let parsed = View::parse(&view);
    // Today and Tomorrow prefill the due date; tag, custom and event views come with
    // their own prefill from the server; All prefills nothing.
    let prefill = match parsed {
        View::Today => Prefill {
            due_date: Some(today.clone()),
            ..Prefill::default()
        },
        View::Tomorrow => Prefill {
            due_date: Some(next_day(&today)),
            ..Prefill::default()
        },
        _ => prefill,
    };
    // The event view marks tasks that are not due before the start (EV001).
    let event_start = event.as_ref().map(|e| e.start_date.clone());
    let header = event.map(|e| {
        let dates = format!(
            "{} – {}",
            short_date(&e.start_date, &today),
            short_date(&e.end_date, &today)
        );
        let paused = match e.paused {
            1 => "1 task paused".to_owned(),
            n => format!("{n} tasks paused"),
        };
        view! {
            <header class="event-header">
                <h2>{e.name}</h2>
                <p class="muted">{dates}" · "{paused}</p>
            </header>
        }
    });
    view! {
        {header}
        <CreateForm create=create view=view.clone() prefill=prefill today=today.clone() draft=draft/>
        {if active.is_empty() {
            view! { <p class="muted">"No tasks yet."</p> }.into_any()
        } else {
            view! {
                <ol class="task-list">
                    <TaskRows tasks=active checked=false view=view.clone() today=today.clone()
                        event_start=event_start check=check open_task=open_task
                        on_menu=on_menu/>
                </ol>
            }.into_any()
        }}
        {(!completed.is_empty()).then(|| view! {
            <section class="completed-area" aria-labelledby="completed-heading">
                <h2 id="completed-heading">"Completed today"</h2>
                <ol class="task-list">
                    <TaskRows tasks=completed checked=true view=view.clone() today=today.clone()
                        event_start=None check=check open_task=open_task
                        on_menu=on_menu/>
                </ol>
            </section>
        })}
    }
}

/// The create form (`design/TK001-create-task.md`): the title field with a calendar
/// button inside its right edge that opens the due date and start date fields
/// (both optional). Enter creates the task. A `#word` in the title becomes a tag
/// and offers autocomplete. Tags that the view prefills are chips that can be
/// removed; they are sent as handles in the hidden field `tags`. The submit button
/// is invisible but required: with date fields in the form, browsers ignore Enter
/// without one.
#[component]
fn CreateForm(
    create: ServerAction<CreateTask>,
    view: String,
    prefill: Prefill,
    today: String,
    draft: Draft,
) -> impl IntoView {
    let open = RwSignal::new(false);
    let Prefill {
        tags,
        due_date,
        start_date,
    } = prefill;
    let due = Signal::derive(move || {
        draft
            .due
            .get()
            .unwrap_or_else(|| due_date.clone().unwrap_or_default())
    });
    let start = Signal::derive(move || {
        draft
            .start
            .get()
            .unwrap_or_else(|| start_date.clone().unwrap_or_default())
    });
    let chips = Signal::derive(move || {
        let removed = draft.removed_tags.get();
        tags.iter()
            .filter(|tag| !removed.contains(&tag.id))
            .cloned()
            .collect::<Vec<TagView>>()
    });
    let handles = move || {
        chips
            .get()
            .iter()
            .map(|tag| tag.id.clone())
            .collect::<Vec<_>>()
            .join(" ")
    };
    let suggest = Suggest::new();
    let today = Signal::stored(today);
    view! {
        <ActionForm action=create attr:class="task-form">
            <input type="hidden" name="view" value=view/>
            <input type="hidden" name="tags" value=handles/>
            <label class="visually-hidden" for="title">"New task"</label>
            <div class="task-form-row">
                <TagTitleInput id="title" list_id="title-tag-list" value=draft.title
                    suggest=suggest name="title" required=true
                    placeholder="+ Create new task" autofocus=true/>
                <button type="button" class="icon-button secondary"
                    aria-label="Set due date and start date" aria-controls="date-popover"
                    aria-expanded=move || open.get().to_string()
                    on:click=move |_| open.update(|o| *o = !*o)>
                    <svg viewBox="0 0 24 24" width="20" height="20" aria-hidden="true"
                        fill="none" stroke="currentColor" stroke-width="2">
                        <rect x="3" y="5" width="18" height="16" rx="2"/>
                        <path d="M3 10h18M8 3v4M16 3v4"/>
                    </svg>
                </button>
                <button type="submit" class="visually-hidden" tabindex="-1" aria-hidden="true"
                    disabled=move || create.pending().get()>"Create task"</button>
            </div>
            <TagChips tags=chips id_prefix="create"
                on_remove=Callback::new(move |tag: TagView| {
                    draft.removed_tags.update(|removed| removed.push(tag.id));
                })/>
            <div id="date-popover" class="date-popover" hidden=move || !open.get()>
                <DateField label="Due date" name="due_date" value=due today=today
                    on_pick=Callback::new(move |date| draft.due.set(Some(date)))
                    repeat=draft.repeat remind=draft.remind/>
                <DateField label="Start date" name="start_date" value=start today=today
                    on_pick=Callback::new(move |date| draft.start.set(Some(date)))/>
            </div>
        </ActionForm>
    }
}
