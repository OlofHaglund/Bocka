//! The "Notifications on this device" section of the settings page (APP005,
//! APP006, `design/settings.md`): a switch that turns push notifications off or on
//! for this browser only.
//!
//! The state is read in the browser: On when the browser has a push subscription
//! and the device was not switched off; Off otherwise; a browser that blocks
//! notifications disables the switch. A subscription that the browser still has is
//! stored on the server again when the section loads, so the server knows it even
//! after a password change deleted it. Off first removes the server row by its
//! exact endpoint, then unsubscribes in the browser and remembers "off" in
//! `localStorage`; On asks for permission, subscribes, stores the subscription
//! (TK006 rules) and forgets "off". The page text is fixed; nothing here shows
//! request data.

use leptos::{prelude::*, task::spawn_local};

use super::browser;
use crate::{
    reminders::api::{push_public_key, remove_push_subscription, save_push_subscription},
    tasks::{api::error_code, messages::task_error_message},
};

/// What this browser says about notifications.
#[derive(Clone, Debug, PartialEq, Eq)]
enum PushState {
    /// Not asked yet (the server-rendered page, and the first moment in the browser).
    Checking,
    /// The browser cannot show push notifications here.
    Unsupported,
    /// The browser blocks notifications for this site.
    Blocked,
    /// On, with this browser's endpoint.
    On(String),
    /// Off.
    Off,
    /// A switch action is running.
    Busy,
}

/// The switch and its status line.
#[component]
pub fn NotificationsSection() -> impl IntoView {
    let state = RwSignal::new(PushState::Checking);
    let note = RwSignal::new(String::new());
    Effect::new(move |_| {
        browser::push_status(move |answer| match answer.split_once('\n') {
            Some(("on", endpoint)) => {
                state.set(PushState::On(endpoint.to_owned()));
                renew_on_server();
            }
            _ => state.set(match answer.as_str() {
                "unsupported" => PushState::Unsupported,
                "denied" => PushState::Blocked,
                _ => PushState::Off,
            }),
        });
    });
    let checked = move || matches!(state.get(), PushState::On(_));
    let disabled = move || !matches!(state.get(), PushState::On(_) | PushState::Off);
    let toggle = move |ev: leptos::ev::MouseEvent| {
        // The switch only moves when the state signal changes, so a failed
        // action leaves it where it was.
        ev.prevent_default();
        match state.get_untracked() {
            PushState::On(endpoint) => turn_off(state, note, endpoint),
            PushState::Off => turn_on(state, note),
            _ => {}
        }
    };
    let status = move || match state.get() {
        PushState::Checking => "Checking this browser…".to_owned(),
        PushState::Unsupported => {
            "This browser cannot show notifications here (they need HTTPS).".to_owned()
        }
        PushState::Blocked => {
            "Notifications are blocked in this browser's site settings.".to_owned()
        }
        PushState::On(_) => "Notifications are on for this device.".to_owned(),
        PushState::Off => "Notifications are off for this device.".to_owned(),
        PushState::Busy => "Working…".to_owned(),
    };
    view! {
        <section aria-labelledby="notifications-heading">
            <h2 id="notifications-heading">"Notifications on this device"</h2>
            <label class="switch-row" for="notifications-switch">
                <input id="notifications-switch" type="checkbox" role="switch"
                    prop:checked=checked disabled=disabled
                    aria-describedby="notifications-status"
                    on:click=toggle/>
                <span>{move || if checked() { "On" } else { "Off" }}</span>
            </label>
            <p id="notifications-status" class="muted" role="status">
                {status}" "{move || note.get()}
            </p>
        </section>
    }
}

/// Stores the browser's current subscription on the server again (idempotent), so
/// the server knows a device that shows On.
pub(super) fn renew_on_server() {
    spawn_local(async move {
        let Ok(key) = push_public_key().await else {
            return;
        };
        browser::subscribe_push(&key, true, |outcome| {
            if let Some((endpoint, p256dh, auth)) = split_subscription(&outcome) {
                spawn_local(async move {
                    let _ = save_push_subscription(endpoint, p256dh, auth).await;
                });
            }
        });
    });
}

/// Splits the browser's `endpoint\np256dh\nauth` answer; `None` for any other
/// outcome word.
fn split_subscription(outcome: &str) -> Option<(String, String, String)> {
    let mut parts = outcome.split('\n');
    let (endpoint, p256dh, auth) = (parts.next()?, parts.next()?, parts.next()?);
    Some((endpoint.to_owned(), p256dh.to_owned(), auth.to_owned()))
}

/// Off: removes the server row first, then unsubscribes the browser and remembers
/// "off". If the server call fails the state stays On.
fn turn_off(state: RwSignal<PushState>, note: RwSignal<String>, endpoint: String) {
    state.set(PushState::Busy);
    note.set(String::new());
    spawn_local(async move {
        if let Err(e) = remove_push_subscription(endpoint.clone()).await {
            note.set(task_error_message(&error_code(&e)).to_owned());
            state.set(PushState::On(endpoint));
            return;
        }
        browser::set_push_off(true);
        browser::unsubscribe_push(move |outcome| {
            if outcome != "ok" {
                note.set("The browser could not remove its subscription.".to_owned());
            }
            state.set(PushState::Off);
        });
    });
}

/// On: asks for permission, subscribes, stores the subscription and forgets "off".
fn turn_on(state: RwSignal<PushState>, note: RwSignal<String>) {
    state.set(PushState::Busy);
    note.set(String::new());
    spawn_local(async move {
        let key = match push_public_key().await {
            Ok(key) => key,
            Err(e) => {
                note.set(task_error_message(&error_code(&e)).to_owned());
                state.set(PushState::Off);
                return;
            }
        };
        browser::subscribe_push(&key, true, move |outcome| {
            let Some((endpoint, p256dh, auth)) = split_subscription(&outcome) else {
                state.set(match outcome.as_str() {
                    "denied" => PushState::Blocked,
                    "unsupported" => PushState::Unsupported,
                    _ => {
                        note.set("Notifications could not be turned on.".to_owned());
                        PushState::Off
                    }
                });
                return;
            };
            spawn_local(async move {
                match save_push_subscription(endpoint.clone(), p256dh, auth).await {
                    Ok(()) => {
                        browser::set_push_off(false);
                        state.set(PushState::On(endpoint));
                    }
                    Err(e) => {
                        note.set(task_error_message(&error_code(&e)).to_owned());
                        state.set(PushState::Off);
                    }
                }
            });
        });
    });
}
