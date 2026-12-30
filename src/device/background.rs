//! What the server does on its own (`crate::background`), for as long as the app is open:
//! ends timers and forgets what is old. Several tabs may do it at the same time: each pass is
//! one transaction and finds only what is left. No notification is sent.

use std::{cell::Cell, time::Duration};

use leptos::{prelude::set_interval, task::spawn_local};

use crate::{clock, tasks::error::TaskError};

/// Between two passes.
const INTERVAL: Duration = Duration::from_secs(5);
/// Microseconds between two removals of old completed tasks.
const CLEANUP_INTERVAL: i64 = 60 * clock::MINUTE;

thread_local! {
    /// When old completed tasks were last removed; 0 at the start.
    static LAST_CLEANUP: Cell<i64> = const { Cell::new(0) };
    /// A pass is running: a slow one must not pile up.
    static IS_RUNNING: Cell<bool> = const { Cell::new(false) };
}

/// Starts the passes, the first right away.
pub fn start() {
    let pass = || {
        if IS_RUNNING.replace(true) {
            return;
        }
        spawn_local(async {
            if let Err(e) = pass().await {
                leptos::logging::warn!("background work failed: {e}");
            }
            IS_RUNNING.set(false);
        });
    };
    pass();
    set_interval(pass, INTERVAL);
}

/// One pass. With a server, that one ends the timers and removes what is old
/// (`design/sync.md` "When a device syncs").
async fn pass() -> Result<(), TaskError> {
    if !super::is_local() {
        return super::sync::if_due().await;
    }
    let is_cleanup = clock::now() - LAST_CLEANUP.get() >= CLEANUP_INTERVAL;
    let has_changed = super::run(true, move |book| {
        let now = super::now();
        let mut changed = book.end_timers(now)?;
        // They are for push notifications, which need a server.
        book.take_notifications(now.at);
        book.purge_deleted(now.at);
        if is_cleanup {
            changed += book.remove_old_completed(now.at);
        }
        Ok(changed > 0)
    })
    .await?;
    if has_changed {
        super::tabs::show_here();
    }
    if is_cleanup {
        LAST_CLEANUP.set(clock::now());
    }
    Ok(())
}
