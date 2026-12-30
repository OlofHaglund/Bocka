//! What the owner sees of the sync (`design/sync.md` "Pages"): a line at the top of the page
//! when something needs attention, and the sections of the settings.

use leptos::{prelude::*, task::spawn_local};

use super::{
    browser, local,
    sync_state::{self, Connection, SyncState},
};
use crate::{
    clock::SECOND,
    sync::api::{DeviceSeen, list_devices},
    tasks::messages::task_error_message,
};

/// "1 change waits" or "3 changes wait".
fn waiting_text(count: usize) -> String {
    match count {
        1 => "1 change waits to be sent.".to_owned(),
        n => format!("{n} changes wait to be sent."),
    }
}

/// How long ago something was, as part of a sentence.
fn ago(then: i64) -> String {
    let minutes = (browser::now_seconds() - then).max(0) / 60;
    match (minutes, minutes / 60, minutes / (24 * 60)) {
        (0, ..) => "just now".to_owned(),
        (1, ..) => "1 minute ago".to_owned(),
        (n, 0, _) => format!("{n} minutes ago"),
        (_, 1, _) => "1 hour ago".to_owned(),
        (_, n, 0) => format!("{n} hours ago"),
        (.., 1) => "1 day ago".to_owned(),
        (.., n) => format!("{n} days ago"),
    }
}

/// Runs something on the device; nothing on the server, where no button is pressed.
macro_rules! on_device {
    ($work:expr) => {
        #[cfg(feature = "hydrate")]
        spawn_local(async move {
            $work.await;
        })
    };
}

/// The line that says what is wrong, if anything is. All is well while changes wait for the
/// short time that sending takes.
#[component]
pub fn SyncNotice() -> impl IntoView {
    let state = sync_state::signal();
    let refused = state.clone();
    let connection = move || {
        let SyncState { connection, copy } = state.get();
        let waiting = (copy.waiting > 0).then(|| waiting_text(copy.waiting));
        match connection {
            Connection::Synced => None,
            Connection::Unreachable if !copy.has_copy => Some(
                view! { "The server can't be reached, and your tasks are not on this device yet." }
                    .into_any(),
            ),
            // Working without the server is fine as long as nothing waits for it.
            Connection::Unreachable => waiting
                .map(|waiting| view! { "The server can't be reached. "{waiting} }.into_any()),
            Connection::LoginNeeded => Some(
                view! {
                    <span>"Log in again to sync this device. "{waiting}</span>
                    <a class="button-link" href="/login" rel="external">"Log in"</a>
                }
                .into_any(),
            ),
            Connection::OtherVersion => Some(
                view! {
                    <span>"The server has another version of Bocka. Reload the page to sync. "{waiting}</span>
                    <button type="button" class="secondary" on:click=|_| browser::go("/")>"Reload"</button>
                }
                .into_any(),
            ),
            Connection::OtherData => Some(view! { <OtherData/> }.into_any()),
        }
    };
    view! {
        {move || connection().map(|line| view! {
            <div class="notice-banner sync-notice" role="status">{line}</div>
        })}
        {move || {
            let codes = refused.get().copy.refused;
            (!codes.is_empty()).then(|| view! {
                <div class="error-banner sync-notice" role="alert">
                    <span>
                        {match codes.len() {
                            1 => "The server did not accept a change made on this device: ".to_owned(),
                            n => format!("The server did not accept {n} changes made on this device: "),
                        }}
                        {codes.iter().fold(Vec::<&str>::new(), |mut texts, code| {
                            let text = task_error_message(code);
                            if !texts.contains(&text) {
                                texts.push(text);
                            }
                            texts
                        }).join(" ")}
                    </span>
                    <button type="button" class="secondary" aria-label="Close message"
                        on:click=move |_| { on_device!(crate::device::sync::forget_refused()); }>"×"</button>
                </div>
            })
        }}
    }
}

/// The question when the server has other data than this device: nothing is replaced before
/// the owner has chosen.
#[component]
fn OtherData() -> impl IntoView {
    let error = RwSignal::new(String::new());
    let sure = RwSignal::new(false);
    view! {
        <span>
            "The server has other data than this device, so nothing is synced. To use the server's data, the tasks on this device are deleted. Download a backup first if you want to keep them; you can restore it on the server in the settings."
        </span>
        <button type="button" class="secondary"
            on:click=move |_| local::download(error, || ())>"Download backup"</button>
        <button type="button" class="secondary" on:click=move |_| {
            if sure.get_untracked() {
                on_device!(crate::device::sync::take_server_data());
            }
            sure.set(true);
        }>
            {move || if sure.get() {
                "Yes, delete the tasks on this device"
            } else {
                "Use the server's data"
            }}
        </button>
        {move || error.get()}
    }
}

/// The settings section that says where the tasks are, whether they are synced, and which
/// devices sync.
#[component]
pub fn SyncSection() -> impl IntoView {
    let state = sync_state::signal();
    let own = state.clone();
    let devices = RwSignal::new(Vec::<DeviceSeen>::new());
    let id = Memo::new(move |_| own.get().copy.device);
    Effect::new(move |_| {
        if let Some(id) = id.get() {
            spawn_local(async move {
                // Without a connection the list stays empty.
                if let Ok(seen) = list_devices(id).await {
                    devices.set(seen);
                }
            });
        }
    });
    let line = |device: DeviceSeen| {
        let name = if device.is_this {
            "This device"
        } else {
            "Another device"
        };
        view! { <li>{name}": "{ago(device.synced_at)}</li> }
    };
    view! {
        <section aria-labelledby="place-heading">
            <h2 id="place-heading">"Where your tasks are"</h2>
            <p>"Your tasks are on your server. Every device where you are logged in has a copy, so Bocka also works without a connection. Logging out deletes the copy on that device."</p>
            <p role="status">
                {move || {
                    let copy = state.get().copy;
                    let synced = match copy.synced_at {
                        None => "This device has not synced yet.".to_owned(),
                        Some(at) => format!("Last synced: {}.", ago(at / SECOND)),
                    };
                    let waiting = match copy.waiting {
                        0 => "No changes wait to be sent.".to_owned(),
                        n => waiting_text(n),
                    };
                    format!("{synced} {waiting}")
                }}
            </p>
            <Show when=move || devices.with(|list| !list.is_empty())>
                <h3>"Devices that synced in the last 90 days"</h3>
                <ul class="device-list">{move || devices.get().into_iter().map(line).collect_view()}</ul>
            </Show>
        </section>
    }
}

/// Log out in the settings: this device, after sending what waits and asking when that is not
/// possible.
#[component]
pub fn LogoutForm(
    /// This browser's push address, empty without one.
    endpoint: RwSignal<String>,
) -> impl IntoView {
    let busy = RwSignal::new(false);
    let sure = RwSignal::new(false);
    let note = RwSignal::new(String::new());
    let log_out = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        busy.set(true);
        #[cfg(feature = "hydrate")]
        spawn_local(async move {
            use crate::device::sync::{Refusal, log_out};
            let result = log_out(sure.get_untracked(), endpoint.get_untracked()).await;
            busy.set(false);
            sure.set(matches!(result, Err(Refusal::Waiting(_))));
            note.set(match result {
                Ok(()) => String::new(),
                Err(Refusal::Waiting(count)) => format!(
                    "{} The server doesn't take them now, and logging out deletes them.",
                    waiting_text(count)
                ),
                Err(Refusal::Unreachable) => {
                    "The server can't be reached, so you are still logged in.".to_owned()
                }
            });
        });
        #[cfg(not(feature = "hydrate"))]
        let _ = (sure, endpoint);
    };
    view! {
        <form on:submit=log_out>
            <p>"Log out on this device. Your tasks are deleted from it and its notifications stop until you log in again."</p>
            <p class="field-error" role="alert" hidden=move || note.with(String::is_empty)>
                {move || note.get()}
            </p>
            <button type="submit" disabled=move || busy.get()>
                {move || if sure.get() { "Log out and lose the changes" } else { "Log out" }}
            </button>
        </form>
    }
}
