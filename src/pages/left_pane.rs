//! The left pane (`design/Left-Pane.md`, VL001, TA002, VL002, EV001): Pinned Views (an
//! inactive placeholder), the default and custom views and the events (after the
//! custom views, with their dates), one link per tag of the user, the buttons
//! that open the create-view and create-event dialogs, and at the bottom the
//! templates icon, a link to the Templates page (TK008, EV002,
//! `design/templates.md`), and the settings icon (`design/Home-Screen.md`), a link
//! to the settings page (APP001 to APP004, `design/settings.md`).
//!
//! Every link is built from a fixed view name or a handle; names of views and tags
//! are user text and appear only as text nodes. Custom views and events (not the
//! default views or tags) carry the context-menu hooks (`data-menu`, `contextmenu`
//! and the menu keys) that open the shared menu with "Delete" (VL003).
//!
//! On mobile (at most 700px, `design/Home-Screen.md` "Mobile") the pane is hidden
//! behind the hamburger button [`MenuButton`] and opens as a full-screen menu with
//! a close button. Without JavaScript the stylesheet shows it below the list and
//! the hamburger is a link to `#left-pane`.

use leptos::{prelude::*, web_sys::Element};

use super::{
    browser,
    context_menu::{MenuRequest, MenuTarget},
    date_picker::short_date,
};
use crate::tasks::{
    api::{EventLink, TagView, ViewLink},
    views::View,
};

/// The pane. `current` is the view being shown (marked with `aria-current`; `None`
/// on the settings and templates pages, where the settings link, or with
/// `templates_page` the templates link, is marked instead),
/// `views`, `events` and `tags` come with the task list; `today` shortens the
/// event dates. Pinned Views is a heading with an
/// empty list: no handler, no form, no server function (GAP-47).
/// `menu_open` is the mobile menu state shared with [`MenuButton`]: the pane gets
/// the class `open`, its close button and Escape set it to false (Escape also
/// returns focus to the hamburger), and so does a click on any link in it.
#[component]
pub fn LeftPane(
    current: Option<View>,
    menu_open: RwSignal<bool>,
    views: Vec<ViewLink>,
    events: Vec<EventLink>,
    tags: Vec<TagView>,
    today: String,
    on_create_view: Callback<()>,
    on_create_event: Callback<()>,
    on_menu: Callback<MenuRequest>,
    #[prop(optional)] templates_page: bool,
) -> impl IntoView {
    let settings_current = current.is_none() && !templates_page;
    let current_value = current.map(|v| v.to_value()).unwrap_or_default();
    let defaults = View::DEFAULTS
        .into_iter()
        .map(|v| {
            let value = v.to_value();
            let label = v.label().unwrap_or_default();
            let is_current = value == current_value;
            view! {
                <li>
                    <a href=format!("/?view={value}") aria-current=is_current.then_some("page")>
                        {label}
                    </a>
                </li>
            }
        })
        .collect_view();
    let custom = {
        let current_value = current_value.clone();
        view! {
            <For each=move || views.clone() key=|v| v.clone() children=move |v| {
                let value = format!("custom:{}", v.id);
                let is_current = value == current_value;
                let (mouse, key) = (
                    MenuTarget::View { id: v.id.clone(), name: v.name.clone() },
                    MenuTarget::View { id: v.id.clone(), name: v.name.clone() },
                );
                view! {
                    <li data-menu=""
                        on:contextmenu=move |ev| on_menu.run(MenuRequest::from_mouse(&ev, mouse.clone()))>
                        <a href=format!("/?view={value}") aria-current=is_current.then_some("page")
                            on:keydown=move |ev| {
                                if let Some(request) = MenuRequest::from_key(&ev, key.clone()) {
                                    on_menu.run(request);
                                }
                            }>
                            {v.name}
                        </a>
                    </li>
                }
            }/>
        }
    };
    let event_links = {
        let current_value = current_value.clone();
        view! {
            <For each=move || events.clone() key=|e| e.clone() children=move |e| {
                let value = format!("event:{}", e.id);
                let is_current = value == current_value;
                let dates = format!(
                    "{} – {}",
                    short_date(&e.start_date, &today),
                    short_date(&e.end_date, &today)
                );
                let (mouse, key) = (
                    MenuTarget::Event { id: e.id.clone(), name: e.name.clone() },
                    MenuTarget::Event { id: e.id.clone(), name: e.name.clone() },
                );
                view! {
                    <li data-menu=""
                        on:contextmenu=move |ev| on_menu.run(MenuRequest::from_mouse(&ev, mouse.clone()))>
                        <a href=format!("/?view={value}") aria-current=is_current.then_some("page")
                            on:keydown=move |ev| {
                                if let Some(request) = MenuRequest::from_key(&ev, key.clone()) {
                                    on_menu.run(request);
                                }
                            }>
                            {e.name}
                            <span class="muted pane-dates">{dates}</span>
                        </a>
                    </li>
                }
            }/>
        }
    };
    let tag_links = view! {
        <For each=move || tags.clone() key=|t| t.clone() children=move |t| {
            let value = format!("tag:{}", t.id);
            let is_current = value == current_value;
            let text = format!("#{}", t.name);
            view! {
                <li>
                    <a href=format!("/?view={value}") aria-current=is_current.then_some("page")>
                        {text}
                    </a>
                </li>
            }
        }/>
    };
    view! {
        <nav id=PANE_ID class="left-pane" class:open=move || menu_open.get() aria-label="Views"
            on:keydown=move |ev| {
                if ev.key() == "Escape" && menu_open.get_untracked() {
                    ev.prevent_default();
                    menu_open.set(false);
                    browser::focus_id(MENU_BUTTON_ID);
                }
            }
            on:click=move |ev| {
                let on_link = event_target::<Element>(&ev)
                    .closest("a")
                    .ok()
                    .flatten()
                    .is_some();
                if on_link {
                    menu_open.set(false);
                }
            }>
            <button type="button" id=CLOSE_BUTTON_ID class="menu-close secondary"
                aria-label="Close menu" on:click=move |_| {
                    menu_open.set(false);
                    browser::focus_id(MENU_BUTTON_ID);
                }>"×"</button>
            <h2>"Pinned Views"</h2>
            <ul class="pane-list"></ul>
            <h2>"Views"</h2>
            <ul class="pane-list">{defaults}{custom}{event_links}</ul>
            <h2>"Tags"</h2>
            <ul class="pane-list">{tag_links}</ul>
            <button type="button" class="secondary" on:click=move |_| on_create_view.run(())>
                "Create new View"
            </button>
            <button type="button" class="secondary" on:click=move |_| on_create_event.run(())>
                "Create new Event"
            </button>
            <div class="pane-footer">
                <TemplatesLink current=templates_page/>
                <SettingsLink current=settings_current/>
            </div>
        </nav>
    }
}

/// The id of the pane, named by the hamburger's `aria-controls` and its no-script
/// link `#left-pane`.
pub const PANE_ID: &str = "left-pane";
/// The id of the hamburger button, which gets focus back when the menu closes.
const MENU_BUTTON_ID: &str = "menu-button";
/// The id of the menu's close button, which gets focus when the menu opens.
const CLOSE_BUTTON_ID: &str = "menu-close";

/// The hamburger (`design/Home-Screen.md` "Mobile"): a button (☰, "Menu") that
/// opens the pane as a full-screen menu, and a link to `#left-pane` for the page
/// without JavaScript. The stylesheet shows them only at a width of at most 700px,
/// the button only once the page is hydrated and the link only before.
#[component]
pub fn MenuButton(menu_open: RwSignal<bool>) -> impl IntoView {
    view! {
        <button type="button" id=MENU_BUTTON_ID class="menu-button secondary"
            aria-label="Menu" aria-controls=PANE_ID
            aria-expanded=move || menu_open.get().to_string()
            on:click=move |_| {
                menu_open.set(true);
                browser::focus_id(CLOSE_BUTTON_ID);
            }>"☰"</button>
        <a href=format!("#{PANE_ID}") class="menu-link" aria-label="Menu">"☰"</a>
    }
}

/// The templates icon: a link to `/templates` with the accessible name
/// "Templates", marked `aria-current="page"` on that page. The SVG is decorative.
#[component]
fn TemplatesLink(current: bool) -> impl IntoView {
    view! {
        <a href="/templates" class="settings-icon templates-icon" aria-label="Templates"
            title="Templates" aria-current=current.then_some("page")>
            <svg viewBox="0 0 24 24" width="20" height="20" aria-hidden="true" focusable="false">
                <path fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"
                    stroke-linejoin="round"
                    d="M8 3h11a2 2 0 0 1 2 2v11 M5 7h11a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V9a2 2 0 0 1 2-2z M7 12h7 M7 16h5"/>
            </svg>
        </a>
    }
}

/// The settings icon: a link to `/settings` with the accessible name "Settings",
/// marked `aria-current="page"` on that page. The SVG is decorative.
#[component]
fn SettingsLink(current: bool) -> impl IntoView {
    view! {
        <a href="/settings" class="settings-icon" aria-label="Settings" title="Settings"
            aria-current=current.then_some("page")>
            <svg viewBox="0 0 24 24" width="20" height="20" aria-hidden="true" focusable="false">
                <path fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"
                    stroke-linejoin="round"
                    d="M12 15a3 3 0 1 0 0-6 3 3 0 0 0 0 6z M19.4 15a1.7 1.7 0 0 0 .3 1.8l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-1.8-.3 1.7 1.7 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1.1-1.5 1.7 1.7 0 0 0-1.8.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0 .3-1.8 1.7 1.7 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.5-1.1 1.7 1.7 0 0 0-.3-1.8l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.8.3H9a1.7 1.7 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1 1.5 1.7 1.7 0 0 0 1.8-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.8V9a1.7 1.7 0 0 0 1.5 1H21a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1z"/>
            </svg>
        </a>
    }
}
