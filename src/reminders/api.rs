//! Server functions for reminders (TK006, APP005): the push subscription, the public VAPID
//! key and the popup list. They do not redirect: errors carry only an error code
//! and set the HTTP status (see [`crate::tasks::api`]). Responses under `/api/`
//! are `private, no-store` (middleware).

use crate::tasks::{
    book::{Book, Moment},
    calls::Ask,
    error::TaskError,
};
use leptos::prelude::*;
use serde::{Deserialize, Serialize};

/// A reminder that fired recently, as shown in the popup. The title is
/// user-written: render as text only.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DueReminder {
    /// The task's handle.
    pub id: String,
    /// The task title.
    pub title: String,
    /// The due date the reminder is for, `YYYY-MM-DD` (with the handle it names a
    /// reminder that was dismissed).
    pub due_date: String,
    /// The reminder time `HH:MM`.
    pub time: String,
}

/// Stores this browser's push subscription (`endpoint`, and the `p256dh` and `auth`
/// keys, base64url). Runs the `Origin` guard first; needs a session. The endpoint
/// must be an `https` address of a known browser push service (`push_endpoint`) and
/// the keys of the right shape (`push_keys`); nothing is written otherwise. At most
/// 10 subscriptions are kept, the oldest are removed.
#[server]
pub async fn save_push_subscription(
    endpoint: String,
    p256dh: String,
    auth: String,
) -> Result<(), ServerFnError> {
    use crate::{reminders::store, tasks::http};
    let caller = http::begin_api().await?;
    store::save(&caller.state.storage, &endpoint, &p256dh, &auth)
        .await
        .map_err(http::reject)
}

/// Removes this browser's push subscription from the server (APP005): deletes the
/// one whose endpoint equals `endpoint` exactly; other devices keep theirs. An
/// unknown, empty or malformed endpoint deletes nothing and is not an error. Runs
/// the `Origin` guard first; needs a session.
#[server]
pub async fn remove_push_subscription(endpoint: String) -> Result<(), ServerFnError> {
    use crate::{
        reminders::store,
        tasks::{error::TaskError, http},
    };
    let caller = http::begin_api().await?;
    caller
        .state
        .storage
        .write(move |tx| {
            store::remove(tx, &endpoint)
                .map(drop)
                .map_err(TaskError::from)
        })
        .await
        .map_err(http::reject)
}

/// The instance's public VAPID key (base64url), which the browser needs to
/// subscribe. Read-only; needs a session (401 without). Only the public half is
/// ever returned.
#[server]
pub async fn push_public_key() -> Result<String, ServerFnError> {
    use crate::{
        reminders::keys,
        tasks::{error::TaskError, http},
    };
    let caller = http::read_caller().await?;
    keys::load_or_create(&caller.state.storage)
        .await
        .map(|keys| keys.public)
        .map_err(|e| http::reject(TaskError::from(e)))
}

/// The active tasks whose reminder fired in the last 12 hours, earliest first (at
/// most 50). Read-only; needs a session (401 without).
#[server(protocol = crate::tasks::calls::Asks)]
pub async fn due_reminders() -> Result<Vec<DueReminder>, ServerFnError> {
    crate::tasks::http::ask(DueReminders {}).await
}

impl Ask<Vec<DueReminder>> for DueReminders {
    fn ask(self, book: &Book, now: Moment<'_>) -> Result<Vec<DueReminder>, TaskError> {
        Ok(book.due_reminders(now))
    }
}
