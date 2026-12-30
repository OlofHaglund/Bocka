//! The page side of connecting a task to another (TK010, `design/subtasks.md`
//! "Connecting by dragging"): the drag state the rows share (what is dragged,
//! which rows are valid drop targets), the "Drop here to make it a task of its
//! own" zone, the notice banner "Moved to subtasks of <parent>." with Undo, and
//! the "Make subtask of…" dialog of the context menu (the keyboard path).
//!
//! In an event view it also moves a task between the phase sections (EV007,
//! `design/events.md` "Moving between phases"): while a task (not a subtask) is
//! dragged, the other sections are drop targets, and a drop there or "Move to
//! <phase>" in the context menu calls `set_task_event_phase` for the event of the
//! view; the banner "Moved to <phase>." offers Undo.
//!
//! Every change of a parent goes through `set_task_parent`, which checks every rule again on
//! the server, so a stale page can only be refused, never break a rule. The
//! highlight of valid targets is a hint built from what the page knows. Titles are
//! text nodes only; the only identifiers in the page are task handles.

use std::{collections::HashMap, time::Duration};

use leptos::{prelude::*, task::spawn_local};

use super::dialog::Modal;
use crate::tasks::{
    api::{TaskRef, error_code},
    event_api::set_task_event_phase,
    messages::task_error_message,
    phases::Phase,
    subtask_api::{list_parent_candidates, set_task_parent},
    subtasks::MAX_SUBTASKS,
};

/// The prefix of a phase section's touch target (`phase:<word>`), as
/// `browser::drop_target_at` returns it.
pub const PHASE_TARGET: &str = "phase:";

/// How long the banner after a move stays.
const BANNER_SECS: u64 = 10;
/// Most parents the "Make subtask of…" dialog shows at once.
const PICKER_MAX: usize = 50;
/// The id of the dialog's filter field.
const FILTER_ID: &str = "parent-filter";

/// The task being dragged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dragged {
    /// The task's handle.
    pub id: String,
    /// The handle of its parent, when it is a subtask.
    pub parent: Option<String>,
    /// False for a parent or a repeating task: it cannot become a subtask, so no
    /// row is a valid target.
    pub movable: bool,
    /// Its phase in the event of the view (EV007); `None` outside an event view
    /// and for a subtask, which no phase section accepts.
    pub phase: Option<Phase>,
}

/// What a row knows about itself as a drop target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    /// The row's task handle.
    pub id: String,
    /// The row is a subtask (nested, or with the "in:" note).
    pub is_subtask: bool,
    /// The row's task has [`MAX_SUBTASKS`] subtasks already.
    pub full: bool,
}

impl Target {
    /// A row's target facts from its handle, subtask state and subtask count.
    pub fn new(id: String, is_subtask: bool, subtasks_total: u32) -> Self {
        let full = usize::try_from(subtasks_total).unwrap_or(usize::MAX) >= MAX_SUBTASKS;
        Self {
            id,
            is_subtask,
            full,
        }
    }
}

/// What the banner shows.
#[derive(Clone, Debug, PartialEq, Eq)]
enum MoveBanner {
    /// "Moved to subtasks of <title>." with Undo.
    Moved {
        /// The moved task.
        task: String,
        /// The new parent's title.
        title: String,
        /// The previous parent, for Undo.
        previous: Option<String>,
    },
    /// "Now a task of its own." with Undo.
    Independent {
        /// The moved task.
        task: String,
        /// The previous parent, for Undo.
        previous: Option<String>,
    },
    /// "Moved to <phase>." with Undo (EV007).
    Phase {
        /// The moved task.
        task: String,
        /// The event whose phase changed.
        event: String,
        /// The new phase.
        phase: Phase,
        /// The phase before, for Undo.
        previous: Phase,
    },
    /// A failure, by error code.
    Failed(String),
}

/// The connecting state of the home page, provided as context so the rows can
/// reach it. `Copy`, like the other page state.
#[derive(Clone, Copy)]
pub struct Connecting {
    /// The task being dragged, if any.
    dragged: RwSignal<Option<Dragged>>,
    /// During a touch drag: the target under the finger (a handle, or `zone`).
    hover: RwSignal<String>,
    /// The titles of the rows that can be targets, by handle (for the banner of a
    /// touch drop, which only knows the handle).
    titles: StoredValue<HashMap<String, String>>,
    /// The banner, if any.
    banner: RwSignal<Option<MoveBanner>>,
    /// The task the "Make subtask of…" dialog is for.
    picker_task: RwSignal<Option<String>>,
    /// Whether that dialog is open.
    picker_open: RwSignal<bool>,
    /// The handle of the event the page shows, if it is an event view (EV007).
    event: StoredValue<Option<String>>,
    /// The page's counter that makes the list fetch again.
    refresh: RwSignal<u32>,
}

impl Connecting {
    /// Nothing dragged. `refresh` is the page's refetch counter.
    pub fn new(refresh: RwSignal<u32>) -> Self {
        Self {
            dragged: RwSignal::new(None),
            hover: RwSignal::new(String::new()),
            titles: StoredValue::new(HashMap::new()),
            banner: RwSignal::new(None),
            picker_task: RwSignal::new(None),
            picker_open: RwSignal::new(false),
            event: StoredValue::new(None),
            refresh,
        }
    }

    /// Remembers the event of the view (`None` outside an event view), for phase
    /// moves (EV007).
    pub fn set_event(self, event: Option<String>) {
        self.event.set_value(event);
    }

    /// Remembers the title of the row `id` for the banner.
    pub fn register(self, id: String, title: String) {
        self.titles.update_value(|map| {
            map.insert(id, title);
        });
    }

    /// Starts a drag of `dragged`.
    pub fn start(self, dragged: Dragged) {
        self.dragged.set(Some(dragged));
    }

    /// Ends a drag without a drop.
    pub fn cancel(self) {
        self.dragged.set(None);
        self.hover.set(String::new());
    }

    /// True while something is dragged (untracked).
    pub fn is_dragging(self) -> bool {
        self.dragged.with_untracked(Option::is_some)
    }

    /// Whether a drop on `target` would be allowed as far as the page knows: not
    /// the dragged task, not a subtask, not its current parent, not a full parent,
    /// and only when the dragged task can become a subtask at all. Tracked, for the
    /// `drop-target` class.
    pub fn accepts(self, target: &Target) -> bool {
        self.dragged
            .with(|dragged| dragged.as_ref().is_some_and(|d| allowed(d, target)))
    }

    /// [`Self::accepts`] without tracking, for event handlers.
    pub fn accepts_untracked(self, target: &Target) -> bool {
        self.dragged
            .with_untracked(|dragged| dragged.as_ref().is_some_and(|d| allowed(d, target)))
    }

    /// Whether the phase section `phase` accepts a drop (EV007): a task that is
    /// not a subtask is dragged in an event view and its phase is another one.
    /// Tracked, for the `drop-target` class.
    pub fn accepts_phase(self, phase: Phase) -> bool {
        self.dragged
            .with(|dragged| dragged.as_ref().is_some_and(|d| phase_allowed(d, phase)))
    }

    /// [`Self::accepts_phase`] without tracking, for event handlers.
    pub fn accepts_phase_untracked(self, phase: Phase) -> bool {
        self.dragged
            .with_untracked(|dragged| dragged.as_ref().is_some_and(|d| phase_allowed(d, phase)))
    }

    /// A drop on the phase section `phase`: the dragged task moves there, when the
    /// section accepts it; otherwise the drag just ends.
    pub fn drop_on_phase(self, phase: Phase) {
        let Some(dragged) = self.dragged.get_untracked() else {
            return;
        };
        self.cancel();
        if let Some(previous) = dragged.phase.filter(|_| phase_allowed(&dragged, phase)) {
            self.move_phase(dragged.id, previous, phase);
        }
    }

    /// Moves `task` from the phase `previous` to `phase` in the event of the view
    /// (EV007: a drop on a section, and "Move to <phase>" in the context menu) and
    /// shows the banner or the failure; the list reloads either way. Nothing
    /// happens outside an event view.
    pub fn move_phase(self, task: String, previous: Phase, phase: Phase) {
        let Some(event) = self.event.get_value() else {
            return;
        };
        spawn_local(async move {
            match set_task_event_phase(task.clone(), event.clone(), phase.as_str().to_owned()).await
            {
                Ok(_) => self.show(MoveBanner::Phase {
                    task,
                    event,
                    phase,
                    previous,
                }),
                Err(e) => self.show(MoveBanner::Failed(error_code(&e))),
            }
            self.refresh.update(|n| *n += 1);
        });
    }

    /// True while a subtask is dragged: the zone that makes it independent shows.
    pub fn zone_shown(self) -> bool {
        self.dragged
            .with(|dragged| dragged.as_ref().is_some_and(|d| d.parent.is_some()))
    }

    /// The touch target under the finger (a handle or `zone`), tracked.
    pub fn hovered(self) -> String {
        self.hover.get()
    }

    /// Sets the touch target under the finger.
    pub fn set_hover(self, target: String) {
        if self.hover.get_untracked() != target {
            self.hover.set(target);
        }
    }

    /// A drop on the row `parent`: the dragged task becomes its subtask.
    pub fn drop_on(self, parent: String) {
        let Some(dragged) = self.dragged.get_untracked() else {
            return;
        };
        self.cancel();
        let title = self
            .titles
            .with_value(|map| map.get(&parent).cloned())
            .unwrap_or_default();
        self.move_task(dragged.id, parent, title);
    }

    /// A drop on the zone: the dragged subtask becomes a task of its own.
    pub fn drop_on_zone(self) {
        let Some(dragged) = self.dragged.get_untracked() else {
            return;
        };
        self.cancel();
        if dragged.parent.is_some() {
            self.make_independent(dragged.id);
        }
    }

    /// Makes `task` a subtask of `parent` (titled `title`) and shows the banner or
    /// the failure; the list reloads either way.
    pub fn move_task(self, task: String, parent: String, title: String) {
        spawn_local(async move {
            match set_task_parent(task.clone(), parent).await {
                Ok(previous) => self.show(MoveBanner::Moved {
                    task,
                    title,
                    previous,
                }),
                Err(e) => self.show(MoveBanner::Failed(error_code(&e))),
            }
            self.refresh.update(|n| *n += 1);
        });
    }

    /// Makes the subtask `task` a task of its own (the zone, and "Make
    /// independent" in the context menu).
    pub fn make_independent(self, task: String) {
        spawn_local(async move {
            match set_task_parent(task.clone(), String::new()).await {
                Ok(previous) => self.show(MoveBanner::Independent { task, previous }),
                Err(e) => self.show(MoveBanner::Failed(error_code(&e))),
            }
            self.refresh.update(|n| *n += 1);
        });
    }

    /// Opens the "Make subtask of…" dialog for `task`.
    pub fn pick_parent(self, task: String) {
        self.picker_task.set(Some(task));
        self.picker_open.set(true);
    }

    /// Shows a banner and hides it after [`BANNER_SECS`] unless it was replaced.
    fn show(self, banner: MoveBanner) {
        self.banner.set(Some(banner.clone()));
        set_timeout(
            move || {
                if self.banner.get_untracked().as_ref() == Some(&banner) {
                    self.banner.set(None);
                }
            },
            Duration::from_secs(BANNER_SECS),
        );
    }

    /// Undo of a phase move: puts `task` back in `previous` in `event`.
    fn undo_phase(self, task: String, event: String, previous: Phase) {
        self.banner.set(None);
        spawn_local(async move {
            if let Err(e) = set_task_event_phase(task, event, previous.as_str().to_owned()).await {
                self.show(MoveBanner::Failed(error_code(&e)));
            }
            self.refresh.update(|n| *n += 1);
        });
    }

    /// Undo: gives `task` its previous parent back (none: independent).
    fn undo(self, task: String, previous: Option<String>) {
        self.banner.set(None);
        spawn_local(async move {
            if let Err(e) = set_task_parent(task, previous.unwrap_or_default()).await {
                self.show(MoveBanner::Failed(error_code(&e)));
            }
            self.refresh.update(|n| *n += 1);
        });
    }
}

/// The page-side rule of a valid target (see [`Connecting::accepts`]).
fn allowed(dragged: &Dragged, target: &Target) -> bool {
    dragged.movable
        && dragged.id != target.id
        && !target.is_subtask
        && !target.full
        && dragged.parent.as_deref() != Some(target.id.as_str())
}

/// The page-side rule of a phase section that accepts a drop (see
/// [`Connecting::accepts_phase`]).
fn phase_allowed(dragged: &Dragged, phase: Phase) -> bool {
    dragged.parent.is_none() && dragged.phase.is_some_and(|own| own != phase)
}

/// The banner after a move: "Moved to subtasks of <parent>." (the title as a text
/// node) or "Now a task of its own.", each with an Undo button that restores the
/// previous parent; "Moved to <phase>." with an Undo button that restores the
/// previous phase (EV007); or the error text of a refused move.
#[component]
pub fn MoveNotice(state: Connecting) -> impl IntoView {
    move || {
        state.banner.get().map(|banner| match banner {
            MoveBanner::Moved {
                task,
                title,
                previous,
            } => view! {
                <p class="notice-banner move-banner" role="status">
                    <span>"Moved to subtasks of "{title}"."</span>
                    <button type="button" class="secondary"
                        on:click=move |_| state.undo(task.clone(), previous.clone())>"Undo"</button>
                </p>
            }
            .into_any(),
            MoveBanner::Independent { task, previous } => view! {
                <p class="notice-banner move-banner" role="status">
                    <span>"Now a task of its own."</span>
                    <button type="button" class="secondary"
                        on:click=move |_| state.undo(task.clone(), previous.clone())>"Undo"</button>
                </p>
            }
            .into_any(),
            MoveBanner::Phase {
                task,
                event,
                phase,
                previous,
            } => view! {
                <p class="notice-banner move-banner" role="status">
                    <span>"Moved to "{phase.label()}"."</span>
                    <button type="button" class="secondary"
                        on:click=move |_| state.undo_phase(task.clone(), event.clone(), previous)>"Undo"</button>
                </p>
            }
            .into_any(),
            MoveBanner::Failed(code) => view! {
                <p class="error-banner" role="alert">{task_error_message(&code)}</p>
            }
            .into_any(),
        })
    }
}

/// The zone at the top of the list, shown only while a subtask is dragged: "Drop
/// here to make it a task of its own". A drop there (mouse, or the end of a touch
/// drag over it) makes the subtask independent.
#[component]
pub fn DropZone(state: Connecting) -> impl IntoView {
    view! {
        <Show when=move || state.zone_shown()>
            <div class="drop-zone" class:drop-hover=move || state.hovered() == "zone"
                on:dragover=move |ev| {
                    if state.is_dragging() {
                        super::browser::allow_drop(&ev);
                    }
                }
                on:drop=move |ev| {
                    ev.prevent_default();
                    state.drop_on_zone();
                }>
                "Drop here to make it a task of its own"
            </div>
        </Show>
    }
}

/// The "Make subtask of…" dialog (the keyboard path of TK010): a filter field and
/// the tasks the chosen task can become a subtask of (from
/// `list_parent_candidates`), each title a button (text node). The list is
/// filtered in the browser as typed (ignoring case) and shows at most
/// [`PICKER_MAX`]. Choosing a task calls `set_task_parent`; on success the dialog
/// closes and the banner offers Undo, on failure the error is shown in the dialog.
#[component]
pub fn ParentPicker(state: Connecting) -> impl IntoView {
    let filter = RwSignal::new(String::new());
    let items = RwSignal::new(None::<Vec<TaskRef>>);
    let error = RwSignal::new(None::<String>);
    Effect::new(move |_| {
        if !state.picker_open.get() {
            return;
        }
        let Some(task) = state.picker_task.get() else {
            return;
        };
        filter.set(String::new());
        items.set(None);
        error.set(None);
        spawn_local(async move {
            let result = list_parent_candidates(task.clone()).await;
            if state.picker_task.get_untracked().as_deref() != Some(task.as_str()) {
                return;
            }
            match result {
                Ok(list) => items.set(Some(list)),
                Err(e) => {
                    items.set(Some(Vec::new()));
                    error.set(Some(error_code(&e)));
                }
            }
        });
    });
    let choose = move |parent: TaskRef| {
        let Some(task) = state.picker_task.get_untracked() else {
            return;
        };
        spawn_local(async move {
            match set_task_parent(task.clone(), parent.id).await {
                Ok(previous) => {
                    state.picker_open.set(false);
                    state.show(MoveBanner::Moved {
                        task,
                        title: parent.title,
                        previous,
                    });
                }
                Err(e) => error.set(Some(error_code(&e))),
            }
            state.refresh.update(|n| *n += 1);
        });
    };
    let matches = move || {
        let needle = filter.get().trim().to_lowercase();
        items.with(|list| {
            list.as_ref().map(|list| {
                list.iter()
                    .filter(|item| needle.is_empty() || item.title.to_lowercase().contains(&needle))
                    .cloned()
                    .collect::<Vec<_>>()
            })
        })
    };
    view! {
        <Modal open=state.picker_open label="Make subtask of" inner_open=Signal::derive(|| false)>
            <h2>"Make subtask of…"</h2>
            <label for=FILTER_ID>"Filter"</label>
            <input type="search" id=FILTER_ID autocomplete="off" autofocus=true
                prop:value=move || filter.get()
                on:input=move |ev| filter.set(event_target_value(&ev))/>
            {move || error.get().map(|code| view! {
                <p class="error-banner" role="alert">{task_error_message(&code)}</p>
            })}
            {move || match matches() {
                None => view! { <p class="muted">"Loading tasks…"</p> }.into_any(),
                Some(found) if found.is_empty() => {
                    view! { <p class="muted">"No task to choose."</p> }.into_any()
                }
                Some(found) => {
                    let total = found.len();
                    let more = (total > PICKER_MAX).then(|| view! {
                        <p class="muted">
                            {format!("Showing {PICKER_MAX} of {total}. Type to narrow the list.")}
                        </p>
                    });
                    let buttons = found
                        .into_iter()
                        .take(PICKER_MAX)
                        .map(|item| {
                            let title = item.title.clone();
                            view! {
                                <li>
                                    <button type="button" class="secondary"
                                        on:click=move |_| choose(item.clone())>{title}</button>
                                </li>
                            }
                        })
                        .collect_view();
                    view! { <ul class="parent-choices">{buttons}</ul>{more} }.into_any()
                }
            }}
        </Modal>
    }
}
