//! What differs on the pages of a Bocka without a server (APP010, `design/local-first.md`):
//! where the tasks are, backup and restore in the browser, and the reminder to make a backup.
//! On the server these parts are never drawn: it makes no pages in that mode.

use leptos::{prelude::*, task::spawn_local};

use super::browser;
use crate::tasks::messages::task_error_message;

/// Days after which the notice about a backup comes back.
const REMIND_DAYS: i64 = 30;
/// Seconds in a day.
const DAY: i64 = 24 * 60 * 60;
/// The name in this browser of when the last backup was made.
const LAST_BACKUP: &str = "last_backup";
/// The name in this browser of when the notice was closed.
const NOTICE_CLOSED: &str = "backup_notice_closed";
/// The file field of the restore form.
const RESTORE_FILE_ID: &str = "restore-file";

/// True when the tasks are in this browser and there is no server behind the pages.
pub fn is_local() -> bool {
    #[cfg(feature = "hydrate")]
    let is_local = crate::device::is_local();
    #[cfg(not(feature = "hydrate"))]
    let is_local = false;
    is_local
}

/// Raises `refresh` when another tab has changed something, so the page fetches again.
pub fn follow_other_tabs(refresh: RwSignal<u32>) {
    #[cfg(feature = "hydrate")]
    if crate::device::is_here() {
        crate::device::tabs::on_change(move || {
            // The page may be gone.
            let _ = refresh.try_update(|n| *n += 1);
        });
    }
    #[cfg(not(feature = "hydrate"))]
    let _ = refresh;
}

/// Downloads a backup. `error` gets the text of a failure; `made` is called after a success.
pub(super) fn download(error: RwSignal<String>, made: impl Fn() + 'static) {
    error.set(String::new());
    spawn_local(async move {
        #[cfg(feature = "hydrate")]
        let result = crate::device::backup::download().await;
        #[cfg(not(feature = "hydrate"))]
        let result: Result<(), &str> = Ok(());
        match result {
            Ok(()) => {
                browser::remember_time(LAST_BACKUP);
                made();
            }
            Err(code) => error.set(task_error_message(code).to_owned()),
        }
    });
}

/// How long ago the last backup was, as a sentence.
fn backup_age(last: i64, now: i64) -> String {
    match (now - last) / DAY {
        _ if last == 0 => "You have no backup yet.".to_owned(),
        ..=0 => "Your last backup is from today.".to_owned(),
        1 => "Your last backup is 1 day old.".to_owned(),
        days => format!("Your last backup is {days} days old."),
    }
}

/// The notice on the home page: the tasks are only here, and how old the backup is. It is
/// shown until a backup is made or it is closed, and again [`REMIND_DAYS`] days later.
#[component]
pub fn BackupNotice() -> impl IntoView {
    let last = browser::remembered_time(LAST_BACKUP);
    let now = browser::now_seconds();
    let seen = last.max(browser::remembered_time(NOTICE_CLOSED));
    let open = RwSignal::new(is_local() && now - seen >= REMIND_DAYS * DAY);
    let error = RwSignal::new(String::new());
    view! {
        <Show when=move || open.get()>
            <div class="notice-banner backup-notice" role="status">
                <span>"Your tasks are only in this browser. If its data is cleared, they are gone. "
                    {backup_age(last, now)}</span>
                <button type="button" class="secondary"
                    on:click=move |_| download(error, move || open.set(false))>"Download backup"</button>
                <button type="button" class="secondary" aria-label="Close backup notice"
                    on:click=move |_| {
                        browser::remember_time(NOTICE_CLOSED);
                        open.set(false);
                    }>"×"</button>
                {move || error.get()}
            </div>
        </Show>
    }
}

/// The settings section that says where the tasks are, with the browser's promise to keep
/// them.
#[component]
pub fn PlaceSection() -> impl IntoView {
    // `None` until the browser has answered.
    let kept = RwSignal::new(None::<bool>);
    let refused = RwSignal::new(false);
    #[cfg(feature = "hydrate")]
    Effect::new(move |_| {
        spawn_local(async move { kept.set(Some(crate::device::backup::is_kept().await)) });
    });
    let ask = move |_| {
        #[cfg(feature = "hydrate")]
        spawn_local(async move {
            let promised = crate::device::backup::keep().await;
            kept.set(Some(promised));
            refused.set(!promised);
        });
    };
    view! {
        <section aria-labelledby="place-heading">
            <h2 id="place-heading">"Where your tasks are"</h2>
            <p>"Your tasks are only in this browser on this device. They are not sent to a server, and other devices don't see them."</p>
            <p>"There is no password: anyone who can use this browser can read them. Clearing the browser's data deletes them."</p>
            <Show when=move || kept.get() == Some(true)>
                <p class="muted">"The browser won't delete them on its own when the disk is full."</p>
            </Show>
            <Show when=move || kept.get() == Some(false)>
                <p>"The browser may delete them on its own when the disk is full."</p>
                <button type="button" class="secondary" on:click=ask>"Ask the browser to keep them"</button>
            </Show>
            <p class="muted" role="status">
                {move || refused.get().then_some("The browser did not agree. Download backups regularly.")}
            </p>
        </section>
    }
}

/// Backup in the settings.
#[component]
pub fn LocalBackupSection() -> impl IntoView {
    let last = RwSignal::new(browser::remembered_time(LAST_BACKUP));
    let error = RwSignal::new(String::new());
    view! {
        <section aria-labelledby="backup-heading">
            <h2 id="backup-heading">"Backup"</h2>
            <p>"Download all tasks, tags, views and events as a JSON file."</p>
            <button type="button" on:click=move |_| {
                download(error, move || last.set(browser::remembered_time(LAST_BACKUP)));
            }>"Download backup"</button>
            // With a server the tasks are not only here, and other devices make backups too.
            <Show when=is_local>
                <p class="muted" role="status">{move || backup_age(last.get(), browser::now_seconds())}</p>
            </Show>
            <p class="field-error" role="alert" hidden=move || error.with(String::is_empty)>
                {move || error.get()}
            </p>
        </section>
    }
}

/// Restore in the settings. As on the server, the answer is the settings page anew, with the
/// counts or an error code in its address.
#[component]
pub fn LocalRestoreSection() -> impl IntoView {
    let busy = RwSignal::new(false);
    let restore = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        busy.set(true);
        #[cfg(feature = "hydrate")]
        spawn_local(async move {
            let address = match crate::device::backup::restore(RESTORE_FILE_ID).await {
                Ok(counts) => format!(
                    "/settings?notice=restored&tasks={}&tags={}&views={}&events={}",
                    counts.tasks, counts.tags, counts.views, counts.events
                ),
                Err(code) => format!("/settings?error={code}"),
            };
            let _ = window().location().set_href(&address);
        });
    };
    view! {
        <section aria-labelledby="restore-heading">
            <h2 id="restore-heading">"Restore"</h2>
            <form on:submit=restore>
                <label for=RESTORE_FILE_ID>"Backup file (.json)"</label>
                <input id=RESTORE_FILE_ID type="file" accept=".json,application/json" required/>
                <p class="warning">
                    "Restoring replaces all tasks, tags, views and events with the ones in the file. This cannot be undone."
                </p>
                <button type="submit" disabled=move || busy.get()>"Restore"</button>
            </form>
        </section>
    }
}
