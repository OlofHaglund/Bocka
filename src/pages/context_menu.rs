//! The context menu shared by the left pane and the task rows (VL003, TK007,
//! `design/deleting.md`, "Context menu").
//!
//! One menu per page, drawn at the pointer (or at the element, for the keyboard)
//! with the item "Delete" (and "Save as template" on an event, EV002). It opens on `contextmenu` (right-click, and long-press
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

/// What the menu was opened on. Names are user text; they are only ever shown as
/// text nodes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuTarget {
    /// A task row (its handle).
    Task {
        /// The task's handle.
        id: String,
    },
    /// A custom view in the pane.
    View {
        /// The view's handle.
        id: String,
        /// The view's name.
        name: String,
    },
    /// An event in the pane.
    Event {
        /// The event's handle.
        id: String,
        /// The event's name.
        name: String,
    },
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
/// template" before "Delete" (EV002), which closes the menu and calls it.
#[component]
pub fn ContextMenu(
    state: MenuState,
    on_delete: Callback<MenuTarget>,
    #[prop(optional)] on_template: Option<Callback<MenuTarget>>,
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
            view! {
                <MenuPopup label="Actions" on_close=Callback::new(move |restore| state.close(restore))>
                    {save}
                    <li role="none">
                        <button type="button" role="menuitem" on:click=move |_| {
                            state.close(false);
                            on_delete.run(target.clone());
                        }>"Delete"</button>
                    </li>
                </MenuPopup>
            }
        })
    }
}
