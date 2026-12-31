//! The home page `/`: left pane (VL001), create form (TK001), the active tasks of
//! the current view (TK002), the tasks completed today (TK003), and the
//! dialogs: the task detail view (TK004), the create-view dialog (VL002) and the
//! create-event dialog (EV001), plus the context menu, the undo banner and the
//! confirmation dialog of deleting (TK007, VL003), and the templates button of the
//! create form and "Save as template" on events (TK008, EV002), and the question
//! "Are all subtasks done?" before a parent with open subtasks is checked (TK009),
//! and connecting a task to another by dragging (TK010: drag state, the drop
//! zone, the banner with Undo, and the "Make subtask of…" dialog).
//! An event view shows its tasks in four phase sections with "Add task" each, and the create
//! form gets a Phase select (EV001 phases).
//!
//! On mobile (at most 700px) the pane is behind the hamburger
//! (`design/Home-Screen.md` "Mobile") and the create form behind the round "+"
//! button (`design/TK001-create-task.md` "Mobile"). Both are hidden by the
//! stylesheet only once the page is hydrated (`data-js` on the layout).
//!
//! The current view is `?view=today|tomorrow|all|tag:<uuid>|custom:<uuid>|event:<uuid>`.
//! Everything user-written (titles, tag and view names) is rendered as a plain text
//! node only, never in an attribute, so markup is escaped. The only identifiers in
//! the HTML are random handles: a task's in the hidden field of its checkbox form
//! (and in an element id), tag and view handles in their links.

use leptos::{html, prelude::*};
use leptos_router::hooks::use_query_map;

use super::{
    browser,
    call_form::CallForm,
    connecting::{Connecting, DropZone, MoveNotice, PHASE_TARGET, ParentPicker},
    context_menu::{ContextMenu, MenuRequest, MenuState, MenuTarget},
    date_picker::{DateField, RepeatState, next_day, short_date},
    delaying::{DelayDialog, DelayNotice, Delaying},
    deleting::{ConfirmDeleteView, Deleting, UndoBanner},
    event_dialog::{EventDialog, EventDialogState},
    left_pane::{LeftPane, MenuButton},
    local::{self, BackupNotice},
    notifications::renew_on_server,
    pinning::{PinError, Pinning},
    reminders::ReminderPopup,
    subtasks::{ConfirmSubtasks, NewSubtask, NewSubtaskDialog, SubtaskConfirm},
    sync_notice::SyncNotice,
    tag_chips::TagChips,
    tag_dialogs::{TagDialog, TagDialogState},
    tag_suggest::{Suggest, TagTitleInput},
    task_dialog::{DetailState, TaskDialog},
    task_rows::TaskRows,
    template_menu::{TemplateButton, TemplateSavedBanner, TemplateSaving},
    timers::{TimerPopup, Timers},
    view_dialog::{ViewDialog, ViewDialogState},
};
use crate::auth::messages::error_message;
use crate::tasks::{
    api::{
        CreateTask, PinnedItem, Prefill, SetTaskCompleted, TagView, TaskList, TaskRef, TaskView,
        list_tasks,
    },
    messages::{task_error_message, task_notice_message},
    phases::Phase,
    recurrence::RecurText,
    template_api::CreateTaskFromTemplate,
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
    /// The phase chosen in an event view (EV001 phases); kept after a create so
    /// several tasks can be added to one section, reset when the view changes.
    phase: RwSignal<Phase>,
    /// Whether the date popover is open.
    dates_open: RwSignal<bool>,
    /// Whether the month calendar of the due date is open.
    due_open: RwSignal<bool>,
    /// Whether the month calendar of the start date is open.
    start_open: RwSignal<bool>,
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
            phase: RwSignal::new(Phase::Before),
            dates_open: RwSignal::new(false),
            due_open: RwSignal::new(false),
            start_open: RwSignal::new(false),
        }
    }

    /// Forgets everything except the title and the phase, and closes the dates (used
    /// after a create and when the view changes).
    fn reset_dates_and_tags(&self) {
        self.due.set(None);
        self.start.set(None);
        self.removed_tags.set(Vec::new());
        self.repeat.set(&RecurText::default());
        self.remind.set(String::new());
        self.dates_open.set(false);
        self.due_open.set(false);
        self.start_open.set(false);
    }
}

/// `/`: no header (`design/Home-Screen.md`); the left pane, and the right pane with
/// the notice and error banners, the create form and the lists of the view.
#[component]
pub fn HomePage() -> impl IntoView {
    let create = ServerAction::<CreateTask>::new();
    let from_template = ServerAction::<CreateTaskFromTemplate>::new();
    let check = ServerAction::<SetTaskCompleted>::new();
    let query = use_query_map();
    let view = Memo::new(move |_| View::parse(&query.read().get("view").unwrap_or_default()));
    // Bumped when the browser wrote a new `tz` cookie, or when a dialog saved
    // something: the list is fetched again.
    let zone_synced = RwSignal::new(0u32);
    let refresh = RwSignal::new(0u32);
    local::follow_other_tabs(refresh);
    let tasks = Resource::new(
        move || {
            (
                view.get(),
                create.version().get(),
                from_template.version().get(),
                check.version().get(),
                zone_synced.get(),
                refresh.get(),
            )
        },
        |(view, ..)| list_tasks(view.to_value()),
    );
    // Read again with every list, so also after a start, stop, check or delete.
    let timers = Timers::new(Signal::derive(move || tasks.track()), refresh);
    provide_context(timers);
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
    let view_dialog = ViewDialogState::new(refresh);
    let tag_dialog = TagDialogState::new(refresh);
    let event_dialog = EventDialogState::new(refresh);
    // Hydrated only: the zone cookie, and an empty form after a create
    // that did not end in an error.
    #[cfg(feature = "hydrate")]
    Effect::new(move |_| {
        // Only a server has to be told.
        if !local::is_local() && super::browser::sync_time_zone() {
            zone_synced.update(|n| *n += 1);
        }
    });
    Effect::new(move |_| {
        create.version().track();
        // `None` before the first create; false or an error when it was refused.
        if matches!(create.value().get_untracked(), None | Some(Ok(true))) {
            draft.title.set(String::new());
            draft.reset_dates_and_tags();
        }
    });
    Effect::new(move |previous: Option<View>| {
        let now = view.get();
        if previous.is_some_and(|p| p != now) {
            draft.reset_dates_and_tags();
            draft.phase.set(Phase::Before);
        }
        now
    });
    let menu = MenuState::new();
    // "Are all subtasks done?" (TK009), asked by the rows and the detail view.
    let subtask_confirm = SubtaskConfirm::new();
    provide_context(subtask_confirm);
    let deleting = Deleting::new(refresh);
    let pinning = Pinning::new(refresh);
    // Connecting by dragging (TK010), reached by the rows through the context.
    let connecting = Connecting::new(refresh);
    let delaying = Delaying::new(refresh);
    let new_subtask = NewSubtask::new(refresh);
    provide_context(connecting);
    let saving = TemplateSaving::new();
    let save_event_template = Callback::new(move |event: String| saving.save_event(event));
    let on_menu = Callback::new(move |request: MenuRequest| menu.open(request));
    let open_task = Callback::new(move |handle: String| detail.show(handle));
    let open_view_dialog = Callback::new(move |()| view_dialog.create());
    let open_event_dialog = Callback::new(move |()| event_dialog.create());
    let menu_open = RwSignal::new(false);
    let create_open = RwSignal::new(false);
    let js = browser::hydrated();
    // After logging in again the server has forgotten this device's push address
    // (APP004, AU007); a device whose notifications are on tells it again.
    Effect::new(move |_| {
        if local::is_local() {
            return;
        }
        browser::push_status(|status| {
            if status.starts_with("on\n") {
                renew_on_server();
            }
        });
    });
    view! {
        <div class="home-layout" data-js=move || js.get().then_some("")>
            <CreateToggle open=create_open/>
            <Transition fallback=|| view! { <p class="muted">"Loading tasks…"</p> }>
                {move || tasks.get().map(|result| match result {
                    Ok(list) => view! {
                        <LeftPane current=Some(View::parse(&list.view)) menu_open=menu_open
                            pinned=list.pinned.clone() views=list.views.clone() events=list.events.clone()
                            tags=list.tags.clone() today=list.today.clone()
                            on_create_view=open_view_dialog
                            on_create_event=open_event_dialog on_menu=on_menu/>
                        <section class="task-page">
                            <div class="pane-bar"><MenuButton menu_open=menu_open/></div>
                            <BackupNotice/>
                            <SyncNotice/>
                            <ReminderPopup open_task=open_task/>
                            <TimerPopup timers=timers open_task=open_task/>
                            {move || query.read().get("notice").and_then(|code| task_notice_message(&code)).map(|text| view! {
                                <p class="notice-banner" role="status">{text}</p>
                            })}
                            {move || query.read().get("error").map(|code| view! {
                                <p class="error-banner" role="alert">{task_error_message(&code)}</p>
                            })}
                            <MoveNotice state=connecting/>
                            <DelayNotice state=delaying today=today open_task=open_task/>
                            <TaskLists list=list create=create from_template=from_template check=check
                                draft=draft create_open=create_open open_task=open_task on_menu=on_menu
                                on_save_event=save_event_template/>
                        </section>
                    }.into_any(),
                    Err(_) => view! {
                        <section class="task-page">
                            <SyncNotice/>
                            <p class="error-banner" role="alert">{error_message("server")}</p>
                        </section>
                    }.into_any(),
                })}
            </Transition>
        </div>
        <TaskDialog state=detail view=shown_view today=today
            on_delete=Callback::new(move |task: String| deleting.delete_task(task))/>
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
            })
            on_step=Callback::new(move |(task, up)| connecting.step(task, up))
            on_create_subtask=Callback::new(move |id: String| {
                let title = connecting.title_of(&id);
                new_subtask.ask(TaskRef { id, title });
            })
            on_make_subtask=Callback::new(move |task| connecting.pick_parent(task))
            on_make_independent=Callback::new(move |task| connecting.make_independent(task))
            on_move_phase=Callback::new(move |(task, from, to)| connecting.move_phase(task, from, to))
            on_tomorrow=Callback::new(move |offer| delaying.to_tomorrow(offer))
            on_delay=Callback::new(move |offer| delaying.choose_day(offer))/>
        <DelayDialog state=delaying today=today/>
        <ParentPicker state=connecting/>
        <NewSubtaskDialog state=new_subtask/>
        <ConfirmDeleteView deleting=deleting current=shown_view/>
        <TagDialog state=tag_dialog current=shown_view/>
        <ConfirmSubtasks state=subtask_confirm/>
        <UndoBanner deleting=deleting/>
        <TemplateSavedBanner state=saving/>
        <PinError state=pinning/>
    }
}

/// The id of the area around the create form, named by the "+" button.
const CREATE_AREA_ID: &str = "create-area";
/// The id of the "+" button, which gets focus back when Escape hides the form.
const CREATE_TOGGLE_ID: &str = "create-toggle";

/// The round "+" button of mobile (`design/TK001-create-task.md` "Mobile"): shows
/// the create form (class `open` on its area) and puts the focus in the title
/// field; while the form is shown it is "×" ("Close") and hides it again. The
/// stylesheet shows it only at a width of at most 700px once the page is hydrated.
#[component]
fn CreateToggle(open: RwSignal<bool>) -> impl IntoView {
    view! {
        <button type="button" id=CREATE_TOGGLE_ID class="create-toggle"
            aria-label=move || if open.get() { "Close" } else { "Create new task" }
            aria-controls=CREATE_AREA_ID aria-expanded=move || open.get().to_string()
            on:click=move |_| {
                let now = !open.get_untracked();
                open.set(now);
                if now {
                    browser::focus_id("title");
                }
            }>
            {move || if open.get() { "×" } else { "+" }}
        </button>
    }
}

/// The create form, the active tasks and the completed-today area of one view.
/// `create_open` is the mobile state of the create form (see [`CreateToggle`]);
/// Escape inside the form hides it, unless a list or the date popover took the key.
/// An event view's header has "Save as template", which calls `on_save_event`
/// with the event's handle (EV002).
#[component]
fn TaskLists(
    list: TaskList,
    create: ServerAction<CreateTask>,
    from_template: ServerAction<CreateTaskFromTemplate>,
    check: ServerAction<SetTaskCompleted>,
    draft: Draft,
    create_open: RwSignal<bool>,
    open_task: Callback<String>,
    on_menu: Callback<MenuRequest>,
    on_save_event: Callback<String>,
) -> impl IntoView {
    let TaskList {
        today,
        view,
        active,
        completed,
        prefill,
        event,
        sub_tags,
        parent_tag,
        pinned,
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
    // The event view groups the tasks by phase and marks the ones whose due date
    // does not fit their phase (EV001 phases).
    let event_period = event
        .as_ref()
        .map(|e| (e.start_date.clone(), e.end_date.clone()));
    let event_id = event.as_ref().map(|e| e.id.clone());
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
        let id = e.id.clone();
        view! {
            <header class="event-header">
                <h2>{e.name}</h2>
                <p class="muted">{dates}" · "{paused}</p>
                <button type="button" class="secondary event-template-button"
                    on:click=move |_| on_save_event.run(id.clone())>"Save as template"</button>
            </header>
        }
    });
    let family = tag_family(sub_tags, parent_tag, &pinned, on_menu);
    if let Some(state) = use_context::<Connecting>() {
        state.set_event(event_id);
    }
    view! {
        {header}
        {family}
        <div id=CREATE_AREA_ID class="create-area" class:open=move || create_open.get()
            on:keydown=move |ev| {
                if ev.key() == "Escape" && create_open.get_untracked() {
                    ev.prevent_default();
                    create_open.set(false);
                    browser::focus_id(CREATE_TOGGLE_ID);
                }
            }>
            <CreateForm create=create from_template=from_template view=view.clone() prefill=prefill
                today=today.clone() draft=draft/>
        </div>
        {use_context::<Connecting>().map(|state| view! { <DropZone state=state/> })}
        {match event_period.clone() {
            Some(period) => view! {
                <PhaseSections tasks=active period=period view=view.clone() today=today.clone()
                    draft=draft create_open=create_open check=check open_task=open_task
                    on_menu=on_menu/>
            }.into_any(),
            None if active.is_empty() => view! { <p class="muted">"No tasks yet."</p> }.into_any(),
            None => view! {
                <ol class="task-list">
                    <TaskRows tasks=active checked=false view=view.clone() today=today.clone()
                        event_period=None check=check open_task=open_task
                        on_menu=on_menu/>
                </ol>
            }.into_any(),
        }}
        {(!completed.is_empty()).then(|| view! {
            <section class="completed-area" aria-labelledby="completed-heading">
                <h2 id="completed-heading">"Completed today"</h2>
                <ol class="task-list">
                    <TaskRows tasks=completed checked=true view=view.clone() today=today.clone()
                        event_period=None check=check open_task=open_task
                        on_menu=on_menu/>
                </ol>
            </section>
        })}
    }
}

/// The active tasks of an event view in four sections in phase order (EV001
/// phases, `design/events.md` "The event view"): each has a heading, an "Add task"
/// button that chooses the phase in the create form (and shows the form on
/// mobile, with the focus in the title field), and its tasks newest first, or
/// "No tasks." `period` is the event's start and end for the due-date marker.
///
/// Moving between phases (EV007, `design/events.md` "Moving between phases"):
/// while a task that is not a subtask is dragged, the other sections get the
/// class `drop-target` (and `drop-hover` under the finger of a touch drag); a
/// drop on a section outside its task rows (the rows stop `dragover` and `drop`)
/// moves the task there through [`Connecting::drop_on_phase`]. `data-phase`
/// names the section for the touch drag.
#[component]
fn PhaseSections(
    tasks: Vec<TaskView>,
    period: (String, String),
    view: String,
    today: String,
    draft: Draft,
    create_open: RwSignal<bool>,
    check: ServerAction<SetTaskCompleted>,
    open_task: Callback<String>,
    on_menu: Callback<MenuRequest>,
) -> impl IntoView {
    let connecting = use_context::<Connecting>();
    Phase::ALL
        .into_iter()
        .map(|phase| {
            let hover_key = format!("{PHASE_TARGET}{}", phase.as_str());
            let in_phase: Vec<TaskView> = tasks
                .iter()
                .filter(|task| {
                    task.phase
                        .as_deref()
                        .and_then(Phase::parse)
                        .unwrap_or_default()
                        == phase
                })
                .cloned()
                .collect();
            let heading_id = format!("phase-{}", phase.as_str());
            let labelled_by = heading_id.clone();
            let list = if in_phase.is_empty() {
                view! { <p class="muted">"No tasks."</p> }.into_any()
            } else {
                view! {
                    <ol class="task-list">
                        <TaskRows tasks=in_phase checked=false view=view.clone()
                            today=today.clone() event_period=Some(period.clone()) check=check
                            open_task=open_task on_menu=on_menu/>
                    </ol>
                }
                .into_any()
            };
            view! {
                <section class="phase-section" aria-labelledby=labelled_by data-phase=phase.as_str()
                    class:drop-target=move || connecting.is_some_and(|state| state.accepts_phase(phase))
                    class:drop-hover=move || connecting.is_some_and(|state| state.hovered() == hover_key)
                    on:dragover=move |ev| {
                        if let Some(state) = connecting
                            && state.accepts_phase_untracked(phase)
                        {
                            browser::allow_drop(&ev);
                        }
                    }
                    on:drop=move |ev| {
                        if let Some(state) = connecting {
                            ev.prevent_default();
                            state.drop_on_phase(phase);
                        }
                    }>
                    <div class="phase-head">
                        <h3 id=heading_id>{phase.label()}</h3>
                        <button type="button" class="secondary phase-add"
                            on:click=move |_| {
                                draft.phase.set(phase);
                                create_open.set(true);
                                browser::focus_id("title");
                            }>
                            "Add task"<span class="visually-hidden">" – "{phase.label()}</span>
                        </button>
                    </div>
                    {list}
                </section>
            }
        })
        .collect_view()
}

/// The links above the list of a tag view (TA003, `design/tags.md` "Sub tags"):
/// "in #parent" for a sub tag and a "Sub tags" line with a link to each sub tag
/// (every level, in the order given). Names are text nodes; each `href` is built
/// from the tag handle only. A sub tag has the context menu with "Pin" or "Unpin"
/// (VL004), since the pane lists only main tags. Nothing when there is neither.
fn tag_family(
    sub_tags: Vec<TagView>,
    parent: Option<TagView>,
    pinned: &[PinnedItem],
    on_menu: Callback<MenuRequest>,
) -> Option<impl IntoView + use<>> {
    if sub_tags.is_empty() && parent.is_none() {
        return None;
    }
    let link = |tag: TagView| {
        let href = format!("/?view=tag:{}", tag.id);
        view! { <a class="task-tag" href=href>{tag.name}</a> }
    };
    let parent = parent.map(|tag| {
        view! { <p class="tag-parent">"in "{link(tag)}</p> }
    });
    let subs = (!sub_tags.is_empty()).then(|| {
        let links = sub_tags
            .into_iter()
            .map(|tag| {
                let target = MenuTarget::Tag {
                    id: tag.id.clone(),
                    pinned: pinned.contains(&PinnedItem::Tag(tag.clone())),
                };
                let on_key = target.clone();
                view! {
                    <li data-menu=""
                        on:contextmenu=move |ev| {
                            on_menu.run(MenuRequest::from_mouse(&ev, target.clone()));
                        }
                        on:keydown=move |ev| {
                            if let Some(request) = MenuRequest::from_key(&ev, on_key.clone()) {
                                on_menu.run(request);
                            }
                        }>
                        {link(tag)}
                    </li>
                }
            })
            .collect_view();
        view! {
            <nav class="sub-tags" aria-label="Sub tags">
                <span class="muted">"Sub tags"</span>
                <ul>{links}</ul>
            </nav>
        }
    });
    Some(view! { <div class="tag-family">{parent}{subs}</div> })
}

/// The create form (`design/TK001-create-task.md`): the title field with a calendar
/// button inside its right edge that opens the due date and start date fields
/// (both optional). Enter creates the task. A `#word` in the title becomes a tag
/// and offers autocomplete. Tags that the view prefills are chips that can be
/// removed; they are sent as handles in the hidden field `tags`. The submit button
/// is invisible but required: with date fields in the form, browsers ignore Enter
/// without one. The date popover closes on a pointer press outside it and outside
/// the calendar button, and on Escape (focus goes back to the calendar button);
/// closing keeps what was chosen and submits nothing. Left of the
/// calendar button sits the templates button (TK008), whose menu creates a task
/// from a template at once through `from_template`.
#[component]
fn CreateForm(
    create: ServerAction<CreateTask>,
    from_template: ServerAction<CreateTaskFromTemplate>,
    view: String,
    prefill: Prefill,
    today: String,
    draft: Draft,
) -> impl IntoView {
    let open = draft.dates_open;
    let popover_ref = NodeRef::<html::Div>::new();
    let button_ref = NodeRef::<html::Button>::new();
    browser::close_on_press_outside(open, move || {
        vec![
            popover_ref.get_untracked().map(Into::into),
            button_ref.get_untracked().map(Into::into),
        ]
    });
    // Escape in the popover or on its button: close, focus back on the button, and
    // stop here so the mobile create form stays open.
    let on_escape = move |ev: leptos::ev::KeyboardEvent| {
        if ev.key() == "Escape" && open.get_untracked() {
            ev.prevent_default();
            ev.stop_propagation();
            open.set(false);
            browser::focus_id(DATE_BUTTON_ID);
        }
    };
    let Prefill {
        tags,
        due_date,
        start_date,
        event,
        phase_dates,
    } = prefill;
    // In an event view the prefilled due date follows the chosen phase until the
    // owner picks a date (EV001 phases).
    let in_event = phase_dates.is_some();
    let due = Signal::derive(move || {
        draft.due.get().unwrap_or_else(|| {
            match &phase_dates {
                Some(dates) => dates.of(draft.phase.get()),
                None => due_date.clone(),
            }
            .unwrap_or_default()
        })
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
    let template_view = view.clone();
    view! {
        <CallForm action=create attr:class="task-form">
            <input type="hidden" name="view" value=view/>
            <input type="hidden" name="tags" value=handles/>
            <label class="visually-hidden" for="title">"New task"</label>
            <div class="task-form-row">
                <TagTitleInput id="title" list_id="title-tag-list" value=draft.title
                    suggest=suggest name="title" required=true
                    placeholder="+ Create new task" autofocus=true/>
                <TemplateButton action=from_template view=template_view/>
                <button type="button" id=DATE_BUTTON_ID class="icon-button secondary"
                    aria-label="Set due date and start date" aria-controls="date-popover"
                    aria-expanded=move || open.get().to_string() node_ref=button_ref
                    on:keydown=on_escape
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
            {in_event.then(|| view! { <PhaseSelect draft=draft event=event.clone().unwrap_or_default()/> })}
            <div id="date-popover" class="date-popover" hidden=move || !open.get()
                node_ref=popover_ref on:keydown=on_escape>
                <DateField label="Due date" name="due_date" value=due today=today
                    on_pick=Callback::new(move |date| draft.due.set(Some(date)))
                    repeat=draft.repeat remind=draft.remind open=draft.due_open/>
                <DateField label="Start date" name="start_date" value=start today=today
                    on_pick=Callback::new(move |date| draft.start.set(Some(date)))
                    open=draft.start_open/>
            </div>
        </CallForm>
    }
}

/// The Phase select of the create form in an event view (EV001 phases), with the
/// event's handle in a hidden field: both go with `create_task`, which writes the
/// phase when the new task is part of the event. Changing the phase moves the
/// prefilled due date, unless the owner has picked one.
#[component]
fn PhaseSelect(draft: Draft, event: String) -> impl IntoView {
    view! {
        <input type="hidden" name="event" value=event/>
        <div class="create-phase">
            <label for="create-phase">"Phase"</label>
            <select id="create-phase" name="phase"
                prop:value=move || draft.phase.get().as_str()
                on:change=move |ev| {
                    if let Some(phase) = Phase::parse(&event_target_value(&ev)) {
                        draft.phase.set(phase);
                    }
                }>
                {Phase::ALL.into_iter().map(|phase| view! {
                    <option value=phase.as_str()
                        selected=move || draft.phase.get() == phase>{phase.label()}</option>
                }).collect_view()}
            </select>
        </div>
    }
}

/// The id of the create form's calendar button.
const DATE_BUTTON_ID: &str = "date-popover-button";
