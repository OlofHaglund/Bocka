//! The server function of the settings page that lists the devices (APP010-A1).

use leptos::prelude::*;
use serde::{Deserialize, Serialize};

/// A device that syncs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceSeen {
    /// It is the one that asks.
    pub is_this: bool,
    /// The last contact, in seconds since 1970.
    pub synced_at: i64,
}

/// The devices that are logged in and have synced, the latest first. `device` is the id of the
/// one that asks. Read-only; needs a session.
#[server]
pub async fn list_devices(device: String) -> Result<Vec<DeviceSeen>, ServerFnError> {
    use crate::{clock, sync::server, tasks::http};
    let caller = http::read_caller().await?;
    let devices = move |tx: &_| server::devices(tx, clock::now());
    let devices = caller.state.storage.read(devices).await;
    let devices = devices.map_err(|e| http::reject(e.into()))?;
    let seen = |(id, synced_at)| DeviceSeen {
        is_this: id == device,
        synced_at: synced_at / clock::SECOND,
    };
    Ok(devices.into_iter().map(seen).collect())
}
