//! What the server does while no page is open: ends timers (TK013), sends reminders (TK006)
//! and the notifications of actions (TK014), and removes what is no longer needed.
//!
//! Each pass is a function of the storage and the time, so tests call it directly;
//! [`spawn`] repeats them for the life of the server. Titles are never logged.

use std::{collections::HashSet, sync::Arc, time::Duration};

use leptos::logging::{log, warn};
use tokio::time::{Instant, MissedTickBehavior, interval};

use crate::{
    auth, clock,
    reminders::{
        delivery::{RunReport, send_to_all},
        sender::PushSender,
        store,
    },
    storage::file::Storage,
    sync,
    tasks::{
        book::{self, Book, Moment},
        error::TaskError,
    },
};

/// Time between two looks for timers whose time is up, and for waiting notifications.
pub const SHORT_INTERVAL: Duration = Duration::from_secs(5);
/// Time between two looks for reminders and expired undo snapshots.
pub const LONG_INTERVAL: Duration = Duration::from_secs(30);
/// Time between two cleanups of sessions, failed logins and old completed tasks.
pub const CLEANUP_INTERVAL: Duration = Duration::from_secs(60 * 60);

/// [`book::change`] at the time `now`, in the time zone the owner was in last.
async fn change_at<T: Send + 'static>(
    storage: &Storage,
    now: i64,
    work: impl FnOnce(&mut Book, Moment<'_>) -> Result<T, TaskError> + Send + 'static,
) -> Result<T, TaskError> {
    book::change(storage, move |book| {
        let zone = book.zone_or_stored(None);
        let now = Moment {
            at: now,
            calendar: &zone,
        };
        work(book, now)
    })
    .await
}

/// Ends the timers whose time is up and runs their actions; returns how many ended.
pub async fn end_timers(storage: &Storage, now: i64) -> Result<usize, TaskError> {
    change_at(storage, now, |book, now| book.end_timers(now)).await
}

/// Sends the reminders that are due to every subscribed device.
///
/// They are marked as handled first, and each task is read again right before it is sent: if
/// it was completed, moved or deleted meanwhile, nothing is sent. So a reminder is sent at
/// most once per due date. If the server stops in between, it is lost; the popup in the app
/// still shows it.
pub async fn send_reminders<S: PushSender>(
    storage: &Storage,
    sender: &S,
    now: i64,
) -> Result<RunReport, TaskError> {
    let due = change_at(storage, now, |book, now| Ok(book.take_due_reminders(now))).await?;
    let mut report = RunReport::default();
    let mut unreachable = HashSet::new();
    for reminder in due {
        if reminder.is_stale {
            report.stale += 1;
            continue;
        }
        let time = reminder.time.to_string();
        let title = book::read(storage, move |book| {
            Ok(book.title_if_still_due(&reminder).map(str::to_owned))
        });
        match title.await {
            Ok(Some(title)) => {
                let payload = serde_json::json!({"title": format!("Due: {title}"), "time": time});
                send(storage, sender, &payload, &mut unreachable, &mut report).await;
            }
            Ok(None) => report.skipped += 1,
            Err(e) => warn!("reminder not sent: {e}"),
        }
    }
    if report != RunReport::default() {
        report.log("reminders");
    }
    Ok(report)
}

/// Sends the waiting notifications of actions to every subscribed device. They are taken out
/// of the queue first: if the server stops in between, they are lost rather than sent twice.
pub async fn send_notifications<S: PushSender>(
    storage: &Storage,
    sender: &S,
    now: i64,
) -> Result<RunReport, TaskError> {
    let waiting = book::change(storage, move |book| Ok(book.take_notifications(now))).await?;
    let mut report = RunReport::default();
    let mut unreachable = HashSet::new();
    for (notification, is_stale) in waiting {
        if is_stale {
            report.stale += 1;
            continue;
        }
        let payload = serde_json::json!({"title": notification.title, "body": notification.body});
        send(storage, sender, &payload, &mut unreachable, &mut report).await;
    }
    if report != RunReport::default() {
        report.log("action notifications");
    }
    Ok(report)
}

/// Sends one `payload` to the devices that are subscribed now.
async fn send<S: PushSender>(
    storage: &Storage,
    sender: &S,
    payload: &serde_json::Value,
    unreachable: &mut HashSet<String>,
    report: &mut RunReport,
) {
    // Read anew each time: a device may have logged out meanwhile.
    match storage.read(store::all).await {
        Ok(subscriptions) => {
            let payload = payload.to_string();
            send_to_all(
                storage,
                sender,
                &subscriptions,
                &payload,
                unreachable,
                report,
            )
            .await;
            report.notified += 1;
        }
        Err(e) => warn!("notification not sent: {e}"),
    }
}

/// Forgets the deleted tasks whose undo has expired (TK007).
pub async fn purge_deleted(storage: &Storage, now: i64) -> Result<usize, TaskError> {
    book::change(storage, move |book| Ok(book.purge_deleted(now))).await
}

/// Removes the tasks checked more than a month ago (TK016).
pub async fn remove_old_completed(storage: &Storage, now: i64) -> Result<usize, TaskError> {
    book::change(storage, move |book| Ok(book.remove_old_completed(now))).await
}

/// Forgets removed records and devices that no device needs any more (`design/sync.md`).
pub async fn forget_old(storage: &Storage, now: i64) -> Result<(), TaskError> {
    let work = move |tx: &mut _| Ok(sync::server::cleanup(tx, now)?);
    storage.write(work).await
}

/// Logs a pass that failed; the loop goes on.
fn log_failure<T>(what: &str, result: Result<T, TaskError>) {
    if let Err(e) = result {
        warn!("{what} failed: {e}");
    }
}

/// Starts the background work, the first pass of each right away. The notifications have a
/// loop of their own, and so have the reminders, so a slow push service doesn't hold up the
/// timers.
pub fn spawn<S: PushSender + 'static>(storage: Storage, sender: Arc<S>) {
    let (timers, outbox, outbox_sender) = (storage.clone(), storage.clone(), sender.clone());
    tokio::spawn(async move {
        let mut ticker = interval(SHORT_INTERVAL);
        ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            ticker.tick().await;
            log_failure("ending timers", end_timers(&timers, clock::now()).await);
        }
    });
    tokio::spawn(async move {
        let mut ticker = interval(SHORT_INTERVAL);
        ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            ticker.tick().await;
            let sent = send_notifications(&outbox, outbox_sender.as_ref(), clock::now());
            log_failure("sending notifications", sent.await);
        }
    });
    tokio::spawn(async move {
        let mut ticker = interval(LONG_INTERVAL);
        ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut last_cleanup: Option<Instant> = None;
        loop {
            ticker.tick().await;
            if last_cleanup.is_none_or(|at| at.elapsed() >= CLEANUP_INTERVAL) {
                // Expired sessions and old failed logins, also when nobody logs in.
                auth::service::cleanup(&storage).await;
                let removed = remove_old_completed(&storage, clock::now());
                log_failure("removing old completed tasks", removed.await);
                log_failure(
                    "forgetting old changes",
                    forget_old(&storage, clock::now()).await,
                );
                last_cleanup = Some(Instant::now());
            }
            let sent = send_reminders(&storage, sender.as_ref(), clock::now());
            log_failure("sending reminders", sent.await);
            let purged = purge_deleted(&storage, clock::now());
            log_failure("forgetting deleted tasks", purged.await);
        }
    });
    log!("background work started");
}

#[cfg(test)]
mod tests;
