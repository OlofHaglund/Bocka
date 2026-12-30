//! Sending a notification to every device, and the report of a pass (TK006, TK014,
//! `design/reminders.md`). What is due is decided in `tasks::book::reminders`, when in
//! [`crate::background`].

use std::collections::HashSet;

use leptos::logging::{log, warn};

use super::{
    sender::PushSender,
    store::{self, Subscription},
};
use crate::{
    clock,
    storage::{StorageError, file::Storage},
};

/// Most reminders, and most notifications of actions, handled in one pass; more are left
/// for the next pass.
pub const MAX_PER_RUN: usize = 50;
/// A reminder whose fire time is older than this many hours is only marked, not sent.
pub const STALE_HOURS: i32 = 24;

/// What one pass did (counts only, never titles).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct RunReport {
    /// Tasks whose reminder was sent (to every subscription).
    pub notified: u32,
    /// Tasks whose reminder was over [`STALE_HOURS`] old: marked, not sent.
    pub stale: u32,
    /// Tasks completed, moved or deleted after they were marked: not sent.
    pub skipped: u32,
    /// Pushes the push services accepted.
    pub delivered: u32,
    /// Pushes that failed (other status, no answer, refused).
    pub failed: u32,
    /// Subscriptions deleted because the push service answered 404 or 410.
    pub removed: u32,
}

impl RunReport {
    /// Logs the counts of a pass, named `what`.
    pub(crate) fn log(&self, what: &str) {
        log!(
            "{what}: notified={} stale={} skipped={} delivered={} failed={} removed_subscriptions={}",
            self.notified,
            self.stale,
            self.skipped,
            self.delivered,
            self.failed,
            self.removed
        );
    }
}

/// Sends one `payload` to every device of `subscriptions` and counts the answers in
/// `report`. A 404 or 410 deletes the subscription; a device that cannot be reached is
/// added to `unreachable` and skipped from then on.
pub(crate) async fn send_to_all<S: PushSender>(
    storage: &Storage,
    sender: &S,
    subscriptions: &[Subscription],
    payload: &str,
    unreachable: &mut HashSet<String>,
    report: &mut RunReport,
) {
    for subscription in subscriptions {
        if unreachable.contains(&subscription.endpoint) {
            continue;
        }
        let stored = match sender.send(subscription, payload).await {
            Ok(200..=299) => {
                report.delivered += 1;
                record(storage, &subscription.endpoint, true).await
            }
            Ok(404 | 410) => {
                report.removed += 1;
                record(storage, &subscription.endpoint, false).await
            }
            Ok(status) => {
                report.failed += 1;
                warn!("push refused by the push service: status={status}");
                Ok(())
            }
            Err(e) => {
                report.failed += 1;
                unreachable.insert(subscription.endpoint.clone());
                warn!("push not sent: {e:?}");
                Ok(())
            }
        };
        if let Err(e) = stored {
            warn!("push result not stored: {e}");
        }
    }
}

/// Stores the answer for a subscription: delivered, or gone (it is deleted).
async fn record(storage: &Storage, endpoint: &str, delivered: bool) -> Result<(), StorageError> {
    let endpoint = endpoint.to_owned();
    storage
        .write(move |tx| {
            if delivered {
                store::mark_success(tx, &endpoint, clock::now())
            } else {
                store::remove(tx, &endpoint).map(drop)
            }
        })
        .await
}
