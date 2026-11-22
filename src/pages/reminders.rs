//! Reminders in the page (TK006): turning on push notifications for this browser
//! and the in-app popup of reminders that fired.
//!
//! Everything user-written (task titles) is a text node only. The browser-only
//! parts (permission, service worker, `localStorage`) live in
//! [`super::browser`] and do nothing on the server.

use std::time::Duration;

use leptos::{prelude::*, task::spawn_local};

use super::browser;
use crate::{
    reminders::api::{DueReminder, due_reminders, push_public_key, save_push_subscription},
    tasks::{api::error_code, messages::task_error_message},
};

/// How often the open page asks for fired reminders.
const POLL: Duration = Duration::from_secs(60);

/// Turns notifications on for this browser: asks for permission, registers the
/// service worker, subscribes with the server's public key and stores the
/// subscription. A problem (blocked, unsupported, refused by the server) is written
/// to `note` as a short text; the reminder itself is saved anyway and the popup
/// still works. Called whenever a reminder time is chosen, so a subscription lost
/// on the server (password change) is renewed. A device that was switched off in
/// the settings (APP005) is not subscribed again: only the switch does that.
pub fn enable_push(note: RwSignal<String>) {
    spawn_local(async move {
        let key = match push_public_key().await {
            Ok(key) => key,
            Err(e) => {
                note.set(task_error_message(&error_code(&e)).to_owned());
                return;
            }
        };
        browser::subscribe_push(&key, false, move |outcome| {
            match outcome.as_str() {
            "off" => note.set(
                "Notifications are turned off on this device (see Settings). The reminder still shows in the app."
                    .to_owned(),
            ),
            "denied" => note.set(
                "Notifications are blocked in this browser. The reminder still shows in the app."
                    .to_owned(),
            ),
            "unsupported" => note.set(
                "This browser cannot show notifications here (they need HTTPS). The reminder still shows in the app."
                    .to_owned(),
            ),
            "error" => note.set(
                "Notifications could not be turned on. The reminder still shows in the app."
                    .to_owned(),
            ),
            subscription => {
                let mut parts = subscription.split('\n');
                let (Some(endpoint), Some(p256dh), Some(auth)) =
                    (parts.next(), parts.next(), parts.next())
                else {
                    note.set("Notifications could not be turned on.".to_owned());
                    return;
                };
                let (endpoint, p256dh, auth) =
                    (endpoint.to_owned(), p256dh.to_owned(), auth.to_owned());
                spawn_local(async move {
                    if let Err(e) = save_push_subscription(endpoint, p256dh, auth).await {
                        note.set(task_error_message(&error_code(&e)).to_owned());
                    }
                });
            }
        }
        });
    });
}

/// The name of a fired reminder in this browser's dismissed list: the task handle
/// and the due date it fired for.
fn dismiss_key(reminder: &DueReminder) -> String {
    format!("{}:{}", reminder.id, reminder.due_date)
}

/// The popup at the top of the right pane: one line per fired reminder (time and
/// title as text) with "Open" (the detail view of the task) and a close button.
/// It asks `due_reminders` on load, every minute, and when the service worker says
/// a push arrived. Closing hides the reminder in this browser only; the task is
/// untouched. A checked task or a moved due date is no longer returned.
#[component]
pub fn ReminderPopup(open_task: Callback<String>) -> impl IntoView {
    let tick = RwSignal::new(0u32);
    let dismissed = RwSignal::new(0u32);
    // Filled in the browser only: an effect never runs on the server, and a resource
    // read there would keep the server-rendered page waiting for it.
    let due = RwSignal::new(Vec::<DueReminder>::new());
    Effect::new(move |_| {
        tick.track();
        spawn_local(async move {
            if let Ok(list) = due_reminders().await {
                due.set(list);
            }
        });
    });
    Effect::new(move |_| {
        if let Ok(handle) = set_interval_with_handle(move || tick.update(|n| *n += 1), POLL) {
            on_cleanup(move || handle.clear());
        }
        browser::on_push_message(move || tick.update(|n| *n += 1));
    });
    let shown = move || {
        dismissed.track();
        due.get()
            .into_iter()
            .filter(|reminder| !browser::reminder_dismissed(&dismiss_key(reminder)))
            .collect::<Vec<_>>()
    };
    view! {
        {move || {
            let list = shown();
            (!list.is_empty()).then(|| view! {
                <div class="reminder-popup" role="alert">
                    <For each=move || list.clone() key=|r| r.clone() children=move |reminder| {
                        let handle = reminder.id.clone();
                        let key = dismiss_key(&reminder);
                        view! {
                            <p class="reminder-line">
                                <span class="reminder-time">{reminder.time.clone()}</span>
                                <span class="reminder-title">{reminder.title.clone()}</span>
                                <button type="button" class="secondary"
                                    on:click=move |_| open_task.run(handle.clone())>"Open"</button>
                                <button type="button" class="secondary" aria-label="Close reminder"
                                    on:click=move |_| {
                                        browser::dismiss_reminder(&key);
                                        dismissed.update(|n| *n += 1);
                                    }>"×"</button>
                            </p>
                        }
                    }/>
                </div>
            })
        }}
    }
}
