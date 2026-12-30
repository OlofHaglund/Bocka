//! What the pages know about the sync (`design/sync.md` "Pages"). The device sets it; on the
//! server it never changes.

use leptos::prelude::*;

use crate::sync::copy::Status;

/// How the last contact with the server went.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Connection {
    /// Well, or there was none yet.
    #[default]
    Synced,
    /// There was no answer.
    Unreachable,
    /// The session has expired.
    LoginNeeded,
    /// The app in this page is not the version of the server.
    OtherVersion,
    /// The server has another data file than the one this device's copy is from.
    OtherData,
}

/// The state of the sync.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncState {
    /// How the last contact went.
    pub connection: Connection,
    /// The copy on this device.
    pub copy: Status,
}

#[cfg(feature = "hydrate")]
thread_local! {
    /// The state of this page.
    static STATE: ArcRwSignal<SyncState> = ArcRwSignal::new(SyncState::default());
}

/// The state, for a view that follows it.
pub fn signal() -> ArcRwSignal<SyncState> {
    #[cfg(feature = "hydrate")]
    return STATE.with(Clone::clone);
    // Threads of the server are shared by all requests.
    #[cfg(not(feature = "hydrate"))]
    ArcRwSignal::new(SyncState::default())
}

/// The state now.
pub fn get() -> SyncState {
    signal().get_untracked()
}

/// Changes the state; the views are only told when it is another one.
pub fn show(change: impl FnOnce(&mut SyncState)) {
    let mut state = get();
    change(&mut state);
    if state != get() {
        signal().set(state);
    }
}
