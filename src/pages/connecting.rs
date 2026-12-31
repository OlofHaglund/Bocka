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
//! It also changes the order (TK017, `design/task-model.md` "Order"): a drop near the top or
//! bottom edge of a row of the same list puts the task there, as "Move up" and "Move down"
//! in the context menu do. `move_task` stores it.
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
    order_api::move_task,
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

/// The part of a row, at its top and at its bottom, where a drop puts a task next to it
/// instead of making it a subtask.
const EDGE: f64 = 0.3;

/// The list a row is in: tasks change places only within one (TK017).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Spot {
    /// For a row under its parent, the parent's handle.
    pub nested_in: Option<String>,
    /// The phase section of an event view, as the list has it.
    pub section: Option<String>,
}

/// The handles of the rows next to a row in its list.
#[derive(Clone, Debug, Default)]
struct Neighbours {
    /// The row above it.
    above: Option<String>,
    /// The row below it.
    below: Option<String>,
}

/// Where on a row a drop lands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// Right above it.
    Above,
    /// On it: the task becomes a subtask.
    On,
    /// Right below it.
    Below,
}

impl Place {
    /// What [`Connecting::hovered`] is over this place of the row `id`.
    pub fn key(self, id: &str) -> String {
        match self {
            Self::Above => format!("above:{id}"),
            Self::On => id.to_owned(),
            Self::Below => format!("below:{id}"),
        }
    }
}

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
    /// The list it is in.
    pub spot: Spot,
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
    /// The list the row is in.
    pub spot: Spot,
}

impl Target {
    /// A row's target facts from its handle, subtask state, subtask count and list.
    pub fn new(id: String, is_subtask: bool, subtasks_total: u32, spot: Spot) -> Self {
        let full = usize::try_from(subtasks_total).unwrap_or(usize::MAX) >= MAX_SUBTASKS;
        Self {
            id,
            is_subtask,
            full,
            spot,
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
    /// The target under the pointer ([`Place::key`], or for a finger also `zone` or a
    /// phase section).
    hover: RwSignal<String>,
    /// The titles and facts of the rows that can be targets, by handle (for a touch
    /// drop, which only knows the handle, and the banner).
    rows: StoredValue<HashMap<String, (String, Target)>>,
    /// The handles of the rows above and below each row in its list.
    neighbours: StoredValue<HashMap<String, Neighbours>>,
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
            rows: StoredValue::new(HashMap::new()),
            neighbours: StoredValue::new(HashMap::new()),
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

    /// Remembers a row by its title and facts.
    pub fn register(self, title: String, target: Target) {
        self.rows.update_value(|map| {
            map.insert(target.id.clone(), (title, target));
        });
    }

    /// The title of the row `id`.
    pub fn title_of(self, id: &str) -> String {
        self.rows
            .with_value(|map| map.get(id).map(|(title, _)| title.clone()))
            .unwrap_or_default()
    }

    /// Remembers the order of the rows of one list.
    pub fn register_order(self, ids: &[String]) {
        self.neighbours.update_value(|map| {
            for (i, id) in ids.iter().enumerate() {
                let above = i.checked_sub(1).and_then(|above| ids.get(above));
                let next = Neighbours {
                    above: above.cloned(),
                    below: ids.get(i + 1).cloned(),
                };
                map.insert(id.clone(), next);
            }
        });
    }

    /// Whether the row `id` has one above and one below it in its list.
    pub fn steps(self, id: &str) -> (bool, bool) {
        let next = self.neighbours_of(id);
        (next.above.is_some(), next.below.is_some())
    }

    /// The rows next to the row `id`.
    fn neighbours_of(self, id: &str) -> Neighbours {
        self.neighbours
            .with_value(|map| map.get(id).cloned())
            .unwrap_or_default()
    }

    /// "Move up" and "Move down" (TK017): the task changes places with the row above or
    /// below it.
    pub fn step(self, task: String, up: bool) {
        let next = self.neighbours_of(&task);
        if let Some(other) = if up { next.above } else { next.below } {
            self.place(task, other, up);
        }
    }

    /// Puts `task` right above or below the row `other` of the same list. The list
    /// reloads; a failure shows in the banner.
    fn place(self, task: String, other: String, above: bool) {
        let is_nested = self.rows.with_value(|map| {
            map.get(&other)
                .is_some_and(|(_, target)| target.spot.nested_in.is_some())
        });
        // Views show the newest first, a parent its oldest subtask.
        let newer = above != is_nested;
        spawn_local(async move {
            if let Err(e) = move_task(task, other, newer).await {
                self.show(MoveBanner::Failed(error_code(&e)));
            }
            self.refresh.update(|n| *n += 1);
        });
    }

    /// Where a drop on `target` lands, `part` of the way down its row (see
    /// `browser::row_part`); `None` when it isn't allowed. Untracked, for event handlers.
    pub fn place_on(self, target: &Target, part: f64) -> Option<Place> {
        self.dragged
            .with_untracked(|dragged| dragged.as_ref().and_then(|d| place_at(d, target, part)))
    }

    /// A drop on `place` of the row `target`.
    pub fn drop_at(self, target: String, place: Place) {
        if place == Place::On {
            return self.drop_on(target);
        }
        let Some(dragged) = self.dragged.get_untracked() else {
            return;
        };
        self.cancel();
        self.place(dragged.id, target, place == Place::Above);
    }

    /// The row and place that a touch is over, from the `row:` lines of
    /// `browser::drop_target_at`: the innermost row that takes the drop.
    pub fn row_at(self, lines: &str) -> Option<(String, Place)> {
        lines.lines().find_map(|line| {
            let (id, part) = line.strip_prefix("row:")?.split_once(' ')?;
            let target = self.rows.with_value(|map| map.get(id).cloned())?.1;
            let place = self.place_on(&target, part.parse().ok()?)?;
            Some((target.id, place))
        })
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

    /// The target under the pointer, tracked.
    pub fn hovered(self) -> String {
        self.hover.get()
    }

    /// Sets the target under the pointer.
    pub fn set_hover(self, target: String) {
        if self.hover.get_untracked() != target {
            self.hover.set(target);
        }
    }

    /// A drop on the row `parent`: the dragged task becomes its subtask.
    fn drop_on(self, parent: String) {
        let Some(dragged) = self.dragged.get_untracked() else {
            return;
        };
        self.cancel();
        let title = self.title_of(&parent);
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

/// Where a drop of `dragged` lands, `part` of the way down the row `target`. Rows of the same
/// list have an edge at the top and the bottom for changing the order (TK017), and half of the
/// row each when the task can't become a subtask. More than 1 is over the row's subtasks,
/// where it can only go below all of them.
fn place_at(dragged: &Dragged, target: &Target, part: f64) -> Option<Place> {
    let can_connect = allowed(dragged, target) && part <= 1.0;
    let can_order = dragged.id != target.id && dragged.spot == target.spot;
    let edge = if can_connect { EDGE } else { 0.5 };
    match (can_connect, can_order) {
        (_, true) if part < edge => Some(Place::Above),
        (_, true) if part >= 1.0 - edge => Some(Place::Below),
        (true, _) => Some(Place::On),
        _ => None,
    }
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
