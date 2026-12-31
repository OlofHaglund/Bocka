//! The rows of the task lists (TK002, TK003, TK004, TA002): checkbox, title
//! button, tags, repeat description and dates. Used for the active list and the completed area.
//! With subtasks (TK009): a parent's subtasks in a nested list inside its row, the
//! "2/5" count, the "in: <parent>" note of a subtask shown without its parent, and
//! the "Are all subtasks done?" question before a parent with open subtasks is
//! checked. With connecting by dragging (TK010): the drag handle of an active row
//! and the row as a drop target ([`super::connecting`]).

use std::time::Duration;

use leptos::{
    prelude::*,
    wasm_bindgen::JsCast,
    web_sys::{DragEvent, Element},
};

use super::{
    browser,
    call_form::CallForm,
    connecting::{Connecting, Dragged, PHASE_TARGET, Place, Spot, Target},
    context_menu::{DelayOffer, MenuRequest, MenuTarget},
    date_picker::short_date,
    subtasks::SubtaskConfirm,
    timers::TimerLeft,
};
use crate::tasks::{
    api::{SetTaskCompleted, TagView, TaskRef, TaskView},
    phases::{Phase, marker},
};

/// The rows of one list, keyed by the whole task. A row must never be reused for
/// another task: the browser keeps a clicked checkbox ticked, whatever the new
/// task's state is, so the next task would appear checked. Keying by the whole
/// task (not only its handle) also rebuilds a row whose title, dates or tags
/// changed. `view` is the canonical view value for the redirect, `open_task` opens
/// the detail view with a task handle. `parent_id` is set for the nested list of
/// a parent's subtasks: the parent's handle (TK010, for dragging).
#[component]
pub fn TaskRows(
    tasks: Vec<TaskView>,
    checked: bool,
    view: String,
    today: String,
    event_period: Option<(String, String)>,
    check: ServerAction<SetTaskCompleted>,
    open_task: Callback<String>,
    on_menu: Callback<MenuRequest>,
    #[prop(optional)] parent_id: Option<String>,
) -> impl IntoView {
    if let Some(state) = use_context::<Connecting>().filter(|_| !checked) {
        let ids: Vec<String> = tasks.iter().map(|task| task.id.clone()).collect();
        state.register_order(&ids);
    }
    view! {
        <For each=move || tasks.clone() key=|task| task.clone() children=move |task| view! {
            <TaskRow task=task checked=checked view=view.clone() today=today.clone()
                event_period=event_period.clone() check=check open_task=open_task
                on_menu=on_menu parent_id=parent_id.clone()/>
        }/>
    }
}

/// One task row: a checkbox (a small form that submits when it changes), the title
/// as a button that opens the detail view (outside the checkbox's label, so only
/// the checkbox ticks the task), and on the right the tags as links, the start date
/// in muted text if the task has not started yet, and the due date. The title is a
/// text node; the checkbox is named through `aria-labelledby` pointing at the
/// button, whose id is built from the task handle. The checkbox form also sends the
/// due date the row shows (`due_date`), which a recurring task needs to be
/// checked only once. A recurring task shows a repeat icon with a short
/// description built from its rule. `event_period` (start and end) is set in an
/// event view and adds the marker for a task whose due date does not fit its phase
/// in the event, or that has none (EV001 phases). An active row
/// (`checked` false) due before `today` (the owner's zone, from the list) is
/// overdue: its date gets the class `overdue` (red) and a visually hidden
/// " (overdue)" (`design/views.md`, TK002-A7).
///
/// Subtasks (TK009, `design/subtasks.md` "Showing subtasks in lists"): a parent
/// shows "done/all" (accessible text "2 of 5 subtasks done") and its subtasks in a
/// `<ul>` inside its `<li>`; a subtask shown without its parent has the note
/// "in: <parent title>", a button that opens the parent (the title as a text
/// node). Checking a parent with open subtasks does not submit: the box is
/// unticked and the page's [`SubtaskConfirm`] asks "Are all subtasks done?"; Yes
/// sends the check with `complete_subtasks`.
///
/// Connecting (TK010, `design/subtasks.md` "Connecting by dragging"), on the home
/// page's active rows only (`checked` false and a [`Connecting`] in context): the
/// row starts with a [`DragHandle`] and, while
/// a task is dragged gets the class `drop-target` when a drop on it is allowed
/// as far as the page knows (not itself, not a subtask, not its current parent,
/// not a parent with 50 subtasks; nothing for a dragged parent or repeating task).
/// A drop is handled by the innermost row that accepts it (`dragover` and `drop` stop there).
/// Near the edges of a row of the same list the drop changes the order (TK017): the class
/// `drop-above` or `drop-below` shows the line where the task goes.
#[component]
fn TaskRow(
    task: TaskView,
    checked: bool,
    view: String,
    today: String,
    event_period: Option<(String, String)>,
    check: ServerAction<SetTaskCompleted>,
    open_task: Callback<String>,
    on_menu: Callback<MenuRequest>,
    parent_id: Option<String>,
) -> impl IntoView {
    let TaskView {
        id,
        title,
        due_date,
        start_date,
        remind_at,
        tags,
        recurrence,
        phase,
        parent,
        subtasks,
        subtasks_done,
        subtasks_total,
    } = task;
    let connecting = use_context::<Connecting>().filter(|_| !checked);
    let is_subtask = parent.is_some() || parent_id.is_some();
    // Its phase in the event of the view (EV007): only an active task that is not
    // a subtask can move between the phase sections.
    let own_phase = phase
        .as_deref()
        .and_then(Phase::parse)
        .filter(|_| !checked && !is_subtask);
    let spot = Spot {
        nested_in: parent_id.clone(),
        section: phase.clone(),
    };
    let is_nested = parent_id.is_some();
    let target = Target::new(id.clone(), is_subtask, subtasks_total, spot.clone());
    let dragged = Dragged {
        id: id.clone(),
        parent: parent_id.or_else(|| parent.as_ref().map(|p| p.id.clone())),
        movable: subtasks_total == 0 && recurrence.is_none(),
        phase: own_phase,
        spot,
    };
    if let Some(state) = connecting {
        state.register(title.clone(), target.clone());
    }
    let drag_handle = connecting.map(|state| view! { <DragHandle state=state dragged=dragged/> });
    let (target_class, target_over, target_drop) = (target.clone(), target.clone(), target);
    let hovers = |place: Place| {
        let key = place.key(&id);
        move || connecting.is_some_and(|state| state.hovered() == key)
    };
    let (is_on, is_above, is_below) = (
        hovers(Place::On),
        hovers(Place::Above),
        hovers(Place::Below),
    );
    let shown_due = due_date.clone().unwrap_or_default();
    let has_open_subtasks = !checked && subtasks_done < subtasks_total;
    let confirm = use_context::<SubtaskConfirm>();
    let confirm_check = {
        let (task, view, due) = (id.clone(), view.clone(), shown_due.clone());
        move || {
            let (task, view, due) = (task.clone(), view.clone(), due.clone());
            Callback::new(move |()| {
                check.dispatch(SetTaskCompleted {
                    task: task.clone(),
                    completed: true,
                    view: view.clone(),
                    due_date: Some(due.clone()),
                    complete_subtasks: Some(true),
                });
            })
        }
    };
    // In an event view: "No due date", or "Due date outside this phase" when the
    // due date does not fit the task's phase (fixed texts; nothing is moved).
    let event_marker = event_period.and_then(|(start, end)| {
        let phase = phase.as_deref().and_then(Phase::parse).unwrap_or_default();
        marker(phase, due_date.as_deref(), &start, &end)
    });
    let moved_on_today = checked && recurrence.is_some();
    let repeat_text = recurrence.and_then(|spec| spec.describe());
    let starts_later = start_date
        .filter(|start| start.as_str() > today.as_str())
        .map(|start| short_date(&start, &today));
    // Both are canonical `YYYY-MM-DD`, so text order is date order.
    let overdue = !checked
        && !today.is_empty()
        && due_date.as_deref().is_some_and(|due| due < today.as_str());
    let delay = (!checked).then(|| DelayOffer::new(id.clone(), due_date.clone(), &today));
    let due_date = due_date.map(|due| short_date(&due, &today));
    // A recurring task checked today is in the active list and in the completed
    // area at once; the ids must differ.
    let title_id = if moved_on_today {
        format!("task-title-done-{id}")
    } else {
        format!("task-title-{id}")
    };
    let handle = id.clone();
    let timer_task = id.clone();
    let (view_for_subtasks, today_for_subtasks) = (view.clone(), today.clone());
    let nested_parent = id.clone();
    // Made when the menu opens: the rows next to this one may have changed.
    let menu_target = {
        let id = id.clone();
        move || {
            let (up, down) = connecting.map_or((false, false), |state| state.steps(&id));
            MenuTarget::Task {
                id: id.clone(),
                subtask: is_subtask,
                active: !checked,
                up,
                down,
                delay: delay.clone(),
                phase: own_phase,
            }
        }
    };
    let (mouse_target, key_target) = (menu_target.clone(), menu_target);
    view! {
        <li data-menu=""
            class:drop-target=move || connecting.is_some_and(|state| state.accepts(&target_class))
            class:drop-hover=is_on
            class:drop-above=is_above
            class:drop-below=is_below
            on:dragover=move |ev| {
                let Some(state) = connecting else { return };
                let place = state.place_on(&target_over, part_of_row(&ev));
                if place.is_none() && is_nested {
                    // The parent's row may take it.
                    return;
                }
                ev.stop_propagation();
                if let Some(place) = place {
                    browser::allow_drop(&ev);
                    state.set_hover(place.key(&target_over.id));
                } else {
                    state.set_hover(String::new());
                }
            }
            on:dragleave=move |ev| {
                if let Some(state) = connecting && browser::has_left(&ev) {
                    state.set_hover(String::new());
                }
            }
            on:drop=move |ev| {
                let Some(state) = connecting else { return };
                let place = state.place_on(&target_drop, part_of_row(&ev));
                if place.is_none() && is_nested {
                    return;
                }
                ev.prevent_default();
                ev.stop_propagation();
                match place {
                    Some(place) => state.drop_at(target_drop.id.clone(), place),
                    None => state.cancel(),
                }
            }
            on:contextmenu=move |ev| {
                // A subtask's row is inside its parent's, which would open its own menu.
                ev.stop_propagation();
                on_menu.run(MenuRequest::from_mouse(&ev, mouse_target()));
            }>
            {drag_handle}
            <CallForm action=check attr:class="task-check">
                <input type="hidden" name="task" value=id/>
                <input type="hidden" name="completed" value=(!checked).to_string()/>
                <input type="hidden" name="view" value=view/>
                <input type="hidden" name="due_date" value=shown_due/>
                <input type="checkbox" checked=checked aria-labelledby=title_id.clone()
                    on:change=move |ev| {
                        let input = event_target::<leptos::web_sys::HtmlInputElement>(&ev);
                        if has_open_subtasks && let Some(confirm) = confirm {
                            input.set_checked(false);
                            confirm.ask(confirm_check());
                            return;
                        }
                        if let Some(form) = input.form() {
                            let _ = form.request_submit();
                        }
                    }/>
                <button type="button" id=title_id class="task-title secondary"
                    on:click=move |_| open_task.run(handle.clone())
                    on:keydown=move |ev| {
                        if let Some(request) = MenuRequest::from_key(&ev, key_target()) {
                            on_menu.run(request);
                        }
                    }>
                    {title}
                </button>
            </CallForm>
            <span class="task-meta">
                {parent.map(|parent| view! { <ParentNote parent=parent open_task=open_task/> })}
                {(subtasks_total > 0).then(|| view! {
                    <span class="subtask-count">
                        <span aria-hidden="true">{format!("{subtasks_done}/{subtasks_total}")}</span>
                        <span class="visually-hidden">
                            {format!("{subtasks_done} of {subtasks_total} subtasks done")}
                        </span>
                    </span>
                })}
                <TaskTags tags=tags/>
                {starts_later.map(|s| view! { <span class="muted">"starts " {s}</span> })}
                {repeat_text.map(|text| view! {
                    <span class="task-repeat">
                        <svg viewBox="0 0 24 24" width="14" height="14" aria-hidden="true"
                            fill="none" stroke="currentColor" stroke-width="2"
                            stroke-linecap="round" stroke-linejoin="round">
                            <path d="M17 2l4 4-4 4"/>
                            <path d="M3 11V9a3 3 0 0 1 3-3h15"/>
                            <path d="M7 22l-4-4 4-4"/>
                            <path d="M21 13v2a3 3 0 0 1-3 3H3"/>
                        </svg>
                        <span class="task-repeat-text">{text}</span>
                    </span>
                })}
                {due_date.map(|d| if overdue {
                    view! {
                        <span class="task-due overdue">
                            {d}<span class="visually-hidden">" (overdue)"</span>
                        </span>
                    }.into_any()
                } else {
                    view! { <span class="task-due">{d}</span> }.into_any()
                })}
                {remind_at.map(|time| view! {
                    <span class="task-remind">
                        <svg viewBox="0 0 24 24" width="14" height="14" aria-hidden="true"
                            fill="none" stroke="currentColor" stroke-width="2"
                            stroke-linecap="round" stroke-linejoin="round">
                            <path d="M18 8a6 6 0 0 0-12 0c0 7-3 9-3 9h18s-3-2-3-9"/>
                            <path d="M13.7 21a2 2 0 0 1-3.4 0"/>
                        </svg>
                        <span class="visually-hidden">"Reminder at "</span>
                        <span class="task-remind-time">{time}</span>
                    </span>
                })}
                {(!checked).then(|| view! { <TimerLeft task=timer_task/> })}
                {event_marker.map(|m| view! { <span class="event-marker">{m}</span> })}
            </span>
            {(!subtasks.is_empty()).then(|| view! {
                <ul class="subtask-list">
                    <TaskRows tasks=subtasks checked=checked view=view_for_subtasks
                        today=today_for_subtasks event_period=None check=check
                        open_task=open_task on_menu=on_menu parent_id=nested_parent/>
                </ul>
            }.into_any())}
        </li>
    }
    // Type-erased: the row contains rows (its subtasks).
    .into_any()
}

/// How far down its row (`browser::row_part`) a drag event is.
fn part_of_row(ev: &DragEvent) -> f64 {
    let row = ev.current_target().and_then(|row| row.dyn_into().ok());
    row.map_or(0.0, |row: Element| browser::row_part(&row, ev.client_y()))
}

/// How long a finger must rest on the handle before a touch drag starts.
const LONG_PRESS: Duration = Duration::from_millis(500);
/// How far (pixels) a finger may move during the long press before it no longer
/// counts as one.
const PRESS_SLOP: i32 = 8;

/// The drag handle of a row (TK010): a grip icon at the left, `aria-hidden` and
/// not focusable (the context menu is the keyboard path). The only place a drag
/// starts, so the checkbox, the title and the tag links never start one.
///
/// Mouse: HTML drag and drop (`draggable`), with the whole row as the drag image;
/// the drag state is set just after `dragstart` (changing the page during it
/// would cancel the drag in some browsers). Touch: a long press of
/// [`LONG_PRESS`] with pointer events starts the drag; the stylesheet gives only
/// the handle `touch-action: none`, so the list still scrolls everywhere else;
/// moving the finger shows the target under it (`drop-hover`), lifting it drops
/// there (on or next to a row that takes it, the zone, or a phase section of an event
/// view, EV007), anywhere else cancels. A
/// touch never starts an HTML drag, and the handle opens no context menu.
#[component]
fn DragHandle(state: Connecting, dragged: Dragged) -> impl IntoView {
    let touch = StoredValue::new(false);
    let touch_drag = StoredValue::new(false);
    let origin = StoredValue::new((0, 0));
    let timer = StoredValue::new(None::<TimeoutHandle>);
    let clear_timer = move || {
        if let Some(handle) = timer.try_update_value(Option::take).flatten() {
            handle.clear();
        }
    };
    let (for_mouse, for_touch) = (dragged.clone(), dragged);
    view! {
        <span class="drag-handle" draggable="true" aria-hidden="true"
            on:contextmenu=|ev| {
                ev.prevent_default();
                ev.stop_propagation();
            }
            on:dragstart=move |ev| {
                ev.stop_propagation();
                if touch.get_value() {
                    ev.prevent_default();
                    return;
                }
                if let Some(row) = event_target::<Element>(&ev).closest("li").ok().flatten() {
                    browser::drag_start(&ev, &row);
                }
                let dragged = for_mouse.clone();
                set_timeout(move || state.start(dragged), Duration::ZERO);
            }
            on:dragend=move |_| state.cancel()
            on:pointerdown=move |ev| {
                let is_touch = ev.pointer_type() == "touch";
                touch.set_value(is_touch);
                if !is_touch {
                    return;
                }
                clear_timer();
                origin.set_value((ev.client_x(), ev.client_y()));
                let dragged = for_touch.clone();
                let handle = set_timeout_with_handle(
                    move || {
                        timer.try_set_value(None);
                        if touch_drag.try_set_value(true).is_none() {
                            state.start(dragged);
                        }
                    },
                    LONG_PRESS,
                );
                timer.set_value(handle.ok());
            }
            on:pointermove=move |ev| {
                if touch_drag.get_value() {
                    ev.prevent_default();
                    let target = browser::drop_target_at(ev.client_x(), ev.client_y());
                    state.set_hover(if target.starts_with("row:") {
                        let row = state.row_at(&target);
                        row.map(|(id, place)| place.key(&id)).unwrap_or_default()
                    } else {
                        target
                    });
                } else if timer.with_value(Option::is_some) {
                    let (x, y) = origin.get_value();
                    if (ev.client_x() - x).abs() > PRESS_SLOP || (ev.client_y() - y).abs() > PRESS_SLOP {
                        clear_timer();
                    }
                }
            }
            on:pointerup=move |ev| {
                clear_timer();
                if !touch_drag.get_value() {
                    return;
                }
                touch_drag.set_value(false);
                let target = browser::drop_target_at(ev.client_x(), ev.client_y());
                if let Some(word) = target.strip_prefix(PHASE_TARGET) {
                    match Phase::parse(word) {
                        Some(phase) => state.drop_on_phase(phase),
                        None => state.cancel(),
                    }
                    return;
                }
                if target == "zone" {
                    return state.drop_on_zone();
                }
                match state.row_at(&target) {
                    Some((row, place)) => state.drop_at(row, place),
                    None => state.cancel(),
                }
            }
            on:pointercancel=move |_| {
                clear_timer();
                if touch_drag.get_value() {
                    touch_drag.set_value(false);
                    state.cancel();
                }
            }>
            <svg viewBox="0 0 24 24" width="16" height="16" fill="currentColor">
                <circle cx="9" cy="6" r="1.6"/>
                <circle cx="15" cy="6" r="1.6"/>
                <circle cx="9" cy="12" r="1.6"/>
                <circle cx="15" cy="12" r="1.6"/>
                <circle cx="9" cy="18" r="1.6"/>
                <circle cx="15" cy="18" r="1.6"/>
            </svg>
        </span>
    }
}

/// The note of a subtask shown without its parent: "in: <parent title>", a button
/// that opens the parent's detail view. The title is a text node.
#[component]
fn ParentNote(parent: TaskRef, open_task: Callback<String>) -> impl IntoView {
    let TaskRef { id, title } = parent;
    view! {
        <button type="button" class="task-parent secondary"
            on:click=move |_| open_task.run(id.clone())>
            "in: "{title}
        </button>
    }
}

/// The tags of a row as links to their views (`/?view=tag:<uuid>`, built from the
/// handle only); the name is a text node. Not inside the title button,
/// so a click on a tag does not open the detail view.
#[component]
fn TaskTags(tags: Vec<TagView>) -> impl IntoView {
    view! {
        <For each=move || tags.clone() key=|tag| tag.clone() children=|tag| {
            let href = format!("/?view=tag:{}", tag.id);
            view! { <a class="task-tag" href=href>{tag.name}</a> }
        }/>
    }
}
