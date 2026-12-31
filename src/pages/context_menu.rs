//! The context menu shared by the left pane and the task rows (VL003, TK007,
//! `design/deleting.md`, "Context menu").
//!
//! One menu per page, drawn at the pointer (or at the element, for the keyboard)
//! with the item "Delete" ("Pin" or "Unpin" on a custom view, event or
//! tag, VL004; "Edit" on a custom view, VL005, and an event, EV003; "Rename" and "Delete" on a tag, TA004; "Save as template" on an event, EV002; "Make
//! subtask of…" on a task, "Create subtask" on an active task that isn't a subtask, TK009,
//! "Move up" and "Move down" on a row with others next to it, TK017, and "Make independent" on a subtask, TK010; "Delay to
//! tomorrow" and "Delay to…" on an active task, TK011; "Move to <phase>" on a
//! task in an event view, EV007). It opens on `contextmenu` (right-click, and long-press
//! on touch through a small browser helper) and on the `ContextMenu` key or
//! `Shift+F10` on the focused link or row title. `role="menu"` with
//! `role="menuitem"`; focus moves into it; Up and Down move, Escape closes and
//! returns focus, a click outside closes, Enter or a click chooses. Only one menu is
//! open at a time (opening replaces the request). The menu holds no user text: it
//! only carries what to delete, as handles and names that the page shows in its own
//! dialog as text nodes.

use leptos::{
    prelude::*,
    wasm_bindgen::JsCast,
    web_sys::{Element, KeyboardEvent, MouseEvent},
};

use super::browser;
use crate::tasks::phases::Phase;

/// What "Delay to tomorrow" and "Delay to…" need to know about a task (TK011).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DelayOffer {
    /// The task's handle.
    pub id: String,
    /// The due date (`YYYY-MM-DD`), empty without one.
    pub due: String,
    /// False when the task is due tomorrow or later already: "Delay to tomorrow"
    /// is then left out.
    pub tomorrow: bool,
}

impl DelayOffer {
    /// The offer for the task `id` due on `due`, with `today` from the list.
    pub fn new(id: String, due: Option<String>, today: &str) -> Self {
        let due = due.unwrap_or_default();
        // Canonical dates, so text order is date order.
        let tomorrow = due.as_str() <= today;
        Self { id, due, tomorrow }
    }
}

/// What the menu was opened on. Names are user text; they are only ever shown as
/// text nodes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuTarget {
    /// A task row (its handle).
    Task {
        /// The task's handle.
        id: String,
        /// The task is a subtask (it gets "Make independent", TK010).
        subtask: bool,
        /// It is not checked: it can get subtasks (TK009).
        active: bool,
        /// There is a row above it in its list (TK017).
        up: bool,
        /// There is a row below it in its list.
        down: bool,
        /// How the task can be delayed (TK011); `None` for a completed row.
        delay: Option<DelayOffer>,
        /// Its phase in the event of the view (EV007); `None` outside an event
        /// view, for a completed row and for a subtask.
        phase: Option<Phase>,
    },
    /// A custom view in the pane.
    View {
        /// The view's handle.
        id: String,
        /// The view's name.
        name: String,
        /// It is pinned (VL004).
        pinned: bool,
    },
    /// An event in the pane.
    Event {
        /// The event's handle.
        id: String,
        /// The event's name.
        name: String,
        /// It is pinned (VL004).
        pinned: bool,
    },
    /// A tag in the pane, or a sub tag above the list of a tag view (VL004).
    Tag {
        /// The tag's handle.
        id: String,
        /// It is pinned.
        pinned: bool,
    },
}

impl MenuTarget {
    /// The view value (`custom:<id>`, `event:<id>`, `tag:<id>`) and whether it is
    /// pinned; `None` for a task, which cannot be pinned.
    pub fn pin_state(&self) -> Option<(String, bool)> {
        match self {
            Self::Task { .. } => None,
            Self::View { id, pinned, .. } => Some((format!("custom:{id}"), *pinned)),
            Self::Event { id, pinned, .. } => Some((format!("event:{id}"), *pinned)),
            Self::Tag { id, pinned } => Some((format!("tag:{id}"), *pinned)),
        }
    }
}

/// A request to open the menu: where (window pixels) and on what.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuRequest {
    /// Left edge, in window pixels.
    pub x: i32,
    /// Top edge, in window pixels.
    pub y: i32,
    /// What it was opened on.
    pub target: MenuTarget,
}

impl MenuRequest {
    /// A request at the pointer of a `contextmenu` event. The browser's own menu is
    /// suppressed.
    pub fn from_mouse(ev: &MouseEvent, target: MenuTarget) -> Self {
        ev.prevent_default();
        Self {
            x: ev.client_x(),
            y: ev.client_y(),
            target,
        }
    }

    /// A request for the `ContextMenu` key or `Shift+F10`, placed under the focused
    /// element; `None` for any other key (which is left alone).
    pub fn from_key(ev: &KeyboardEvent, target: MenuTarget) -> Option<Self> {
        let wanted = ev.key() == "ContextMenu" || (ev.shift_key() && ev.key() == "F10");
        if !wanted {
            return None;
        }
        ev.prevent_default();
        let anchor = ev
            .current_target()
            .and_then(|t| t.dyn_into::<Element>().ok());
        let (x, y) = anchor
            .map(|el| (browser::anchor_x(&el), browser::anchor_y(&el)))
            .unwrap_or_default();
        Some(Self { x, y, target })
    }
}

/// The open menu of a page, if any. `Copy`, like the other page state.
#[derive(Clone, Copy)]
pub struct MenuState(RwSignal<Option<MenuRequest>>);

impl MenuState {
    /// A closed menu.
    pub fn new() -> Self {
        Self(RwSignal::new(None))
    }

    /// Opens the menu for `request` (replacing an open one) and remembers the
    /// focused element for Escape.
    pub fn open(self, request: MenuRequest) {
        browser::remember_focus();
        self.0.set(Some(request));
    }

    /// Closes the menu; `restore` gives focus back to where it was.
    fn close(self, restore: bool) {
        self.0.set(None);
        if restore {
            browser::restore_focus();
        }
    }
}

impl Default for MenuState {
    fn default() -> Self {
        Self::new()
    }
}

/// The shell of a menu (shared by the context menu and the create form's templates
/// menu, TK008): a backdrop that closes it on a click, and the `role="menu"` list
/// with the keys: Up and Down move between the `role="menuitem"` entries, Escape
/// and Tab call `on_close(true)` (focus goes back), a click on the backdrop
/// `on_close(false)`. `children` are the `<li role="none">` entries.
#[component]
pub fn MenuPopup(
    label: &'static str,
    on_close: Callback<bool>,
    children: Children,
) -> impl IntoView {
    view! {
        <div class="context-menu-backdrop"
            on:click=move |_| on_close.run(false)
            on:contextmenu=move |ev| {
                ev.prevent_default();
                on_close.run(false);
            }></div>
        <ul class="context-menu" role="menu" aria-label=label
            on:keydown=move |ev: KeyboardEvent| {
                let menu = ev.current_target().and_then(|t| t.dyn_into::<Element>().ok());
                match ev.key().as_str() {
                    "Escape" | "Tab" => {
                        // Not further: the mobile create form closes on Escape too.
                        ev.prevent_default();
                        ev.stop_propagation();
                        on_close.run(true);
                    }
                    "ArrowDown" | "ArrowUp" => {
                        ev.prevent_default();
                        if let Some(menu) = menu {
                            let delta = if ev.key() == "ArrowDown" { 1 } else { -1 };
                            browser::menu_step(&menu, delta);
                        }
                    }
                    _ => {}
                }
            }>
            {children()}
        </ul>
    }
}

/// The menu itself: nothing while closed. "Delete" closes the menu and calls
/// `on_delete` with the target. With `on_template`, an event also gets "Save as
/// template" before "Delete" (EV002), which closes the menu and calls it. With
/// `on_make_subtask`, a task gets "Make subtask of…", and with
/// `on_make_independent` a subtask also gets "Make independent" (TK010, the
/// keyboard path of dragging); both close the menu and call their callback with
/// the task's handle. With `on_tomorrow` and `on_delay`, an active task first gets
/// "Delay to tomorrow" (when it is due before that) and "Delay to…" (TK011). With
/// `on_move_phase`, a task in an event view then gets "Move to <phase>" for each
/// other phase in phase order (EV007). "Move up" and "Move down" (TK017) call `on_step` with
/// the task's handle and whether it is up, and give the focus back. "Create subtask" calls
/// `on_create_subtask` with the handle (TK009). "Move to <phase>" gets the task's handle, its
/// current phase and the chosen one. With
/// `on_pin`, a custom view, event or tag first gets "Pin" or "Unpin" (VL004), and with
/// `on_edit_view` a custom view then "Edit" (VL005, called with its handle), as an event
/// does with `on_edit_event` (EV003). A tag
/// gets "Rename" with `on_rename_tag` and "Delete" with `on_delete_tag` (TA004, called
/// with its handle), never `on_delete`.
#[component]
pub fn ContextMenu(
    state: MenuState,
    on_delete: Callback<MenuTarget>,
    #[prop(optional)] on_pin: Option<Callback<MenuTarget>>,
    #[prop(optional)] on_edit_view: Option<Callback<String>>,
    #[prop(optional)] on_edit_event: Option<Callback<String>>,
    #[prop(optional)] on_rename_tag: Option<Callback<String>>,
    #[prop(optional)] on_delete_tag: Option<Callback<String>>,
    #[prop(optional)] on_template: Option<Callback<MenuTarget>>,
    #[prop(optional)] on_step: Option<Callback<(String, bool)>>,
    #[prop(optional)] on_create_subtask: Option<Callback<String>>,
    #[prop(optional)] on_make_subtask: Option<Callback<String>>,
    #[prop(optional)] on_make_independent: Option<Callback<String>>,
    #[prop(optional)] on_tomorrow: Option<Callback<DelayOffer>>,
    #[prop(optional)] on_delay: Option<Callback<DelayOffer>>,
    #[prop(optional)] on_move_phase: Option<Callback<(String, Phase, Phase)>>,
) -> impl IntoView {
    Effect::new(move |_| browser::install_long_press());
    Effect::new(move |_| {
        if let Some(request) = state.0.get() {
            browser::focus_menu(request.x, request.y);
        }
    });
    move || {
        state.0.get().map(|request| {
            let MenuRequest { target, .. } = request;
            let pin = on_pin.zip(target.pin_state()).map(|(on_pin, (_, pinned))| {
                let target = target.clone();
                view! {
                    <li role="none">
                        <button type="button" role="menuitem" on:click=move |_| {
                            state.close(false);
                            on_pin.run(target.clone());
                        }>{if pinned { "Unpin" } else { "Pin" }}</button>
                    </li>
                }
            });
            let save = on_template
                .filter(|_| matches!(target, MenuTarget::Event { .. }))
                .map(|on_template| {
                    let target = target.clone();
                    view! {
                        <li role="none">
                            <button type="button" role="menuitem" on:click=move |_| {
                                state.close(false);
                                on_template.run(target.clone());
                            }>"Save as template"</button>
                        </li>
                    }
                });
            let (task, subtask, offer, phase) = match &target {
                MenuTarget::Task {
                    id,
                    subtask,
                    delay,
                    phase,
                    ..
                } => (Some(id.clone()), *subtask, delay.clone(), *phase),
                _ => (None, false, None, None),
            };
            let (parent, steps) = match &target {
                MenuTarget::Task {
                    active,
                    subtask,
                    up,
                    down,
                    ..
                } => (*active && !subtask, [(*up, true), (*down, false)]),
                _ => (false, [(false, true), (false, false)]),
            };
            let steps = on_step.zip(task.clone()).map(|(callback, id)| {
                let offered = steps.into_iter().filter(|(is_there, _)| *is_there);
                offered
                    .map(|(_, up)| {
                        let id = id.clone();
                        view! {
                            <li role="none">
                                <button type="button" role="menuitem" on:click=move |_| {
                                    state.close(true);
                                    callback.run((id.clone(), up));
                                }>{if up { "Move up" } else { "Move down" }}</button>
                            </li>
                        }
                    })
                    .collect_view()
            });
            let move_phase = on_move_phase
                .zip(task.clone())
                .zip(phase)
                .map(|((callback, id), current)| {
                    Phase::ALL
                        .into_iter()
                        .filter(|other| *other != current)
                        .map(|other| {
                            let id = id.clone();
                            view! {
                                <li role="none">
                                    <button type="button" role="menuitem" on:click=move |_| {
                                        state.close(false);
                                        callback.run((id.clone(), current, other));
                                    }>"Move to "{other.label()}</button>
                                </li>
                            }
                        })
                        .collect_view()
                });
            let delay_item = move |label: &'static str, callback: Callback<DelayOffer>, offer: DelayOffer| {
                view! {
                    <li role="none">
                        <button type="button" role="menuitem" on:click=move |_| {
                            state.close(false);
                            callback.run(offer.clone());
                        }>{label}</button>
                    </li>
                }
            };
            let tomorrow = on_tomorrow
                .zip(offer.clone().filter(|offer| offer.tomorrow))
                .map(|(callback, offer)| delay_item("Delay to tomorrow", callback, offer));
            let delay = on_delay
                .zip(offer)
                .map(|(callback, offer)| delay_item("Delay to…", callback, offer));
            let item = move |label: &'static str, callback: Callback<String>, id: String| {
                view! {
                    <li role="none">
                        <button type="button" role="menuitem" on:click=move |_| {
                            state.close(false);
                            callback.run(id.clone());
                        }>{label}</button>
                    </li>
                }
            };
            let edit = match &target {
                MenuTarget::View { id, .. } => on_edit_view.map(|callback| (callback, id)),
                MenuTarget::Event { id, .. } => on_edit_event.map(|callback| (callback, id)),
                _ => None,
            }
            .map(|(callback, id)| item("Edit", callback, id.clone()));
            let tag = match &target {
                MenuTarget::Tag { id, .. } => Some(id.clone()),
                _ => None,
            };
            let rename_tag = on_rename_tag
                .zip(tag.clone())
                .map(|(callback, id)| item("Rename", callback, id));
            let delete_tag = on_delete_tag
                .zip(tag)
                .map(|(callback, id)| item("Delete", callback, id));
            let create_subtask = on_create_subtask
                .filter(|_| parent)
                .zip(task.clone())
                .map(|(callback, id)| item("Create subtask", callback, id));
            let make_subtask = on_make_subtask
                .zip(task.clone())
                .map(|(callback, id)| item("Make subtask of…", callback, id));
            let make_independent = on_make_independent
                .filter(|_| subtask)
                .zip(task)
                .map(|(callback, id)| item("Make independent", callback, id));
            let delete = (!matches!(target, MenuTarget::Tag { .. })).then(|| view! {
                <li role="none">
                    <button type="button" role="menuitem" on:click=move |_| {
                        state.close(false);
                        on_delete.run(target.clone());
                    }>"Delete"</button>
                </li>
            });
            view! {
                <MenuPopup label="Actions" on_close=Callback::new(move |restore| state.close(restore))>
                    {pin}
                    {edit}
                    {rename_tag}
                    {save}
                    {tomorrow}
                    {delay}
                    {steps}
                    {move_phase}
                    {create_subtask}
                    {make_subtask}
                    {make_independent}
                    {delete_tag}
                    {delete}
                </MenuPopup>
            }
        })
    }
}
