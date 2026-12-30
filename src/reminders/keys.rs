//! The instance's VAPID key pair (TK006-A3). Generated once on first use and kept
//! in the storage; the private half never leaves the server and is redacted in
//! `Debug` output.

use std::fmt;

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use web_push_native::{
    jwt_simple::algorithms::ES256KeyPair,
    p256::{SecretKey, elliptic_curve::sec1::ToSec1Point},
};

use crate::storage::{Read, StorageError, Table, Write, file::Storage};

/// The key pair in the storage, under [`KEYS_ID`].
pub(crate) const KEYS: Table<VapidKeys> = Table::new("push_keys");
/// The key of the only record in [`KEYS`].
pub(crate) const KEYS_ID: &str = "vapid";

/// The key pair as stored: both halves base64url without padding.
#[derive(Clone, Serialize, Deserialize)]
pub struct VapidKeys {
    /// The 32-byte private scalar. Never log or send it.
    private: String,
    /// The 65-byte uncompressed public point; given to the page as the
    /// `applicationServerKey`.
    pub public: String,
}

impl fmt::Debug for VapidKeys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VapidKeys")
            .field("private", &"<redacted>")
            .field("public", &self.public)
            .finish()
    }
}

impl VapidKeys {
    /// Generates a fresh key pair.
    fn generate() -> Self {
        let pair = ES256KeyPair::generate();
        let raw = pair.to_bytes();
        let secret = SecretKey::from_slice(&raw).expect("a generated key is valid");
        let point = secret.public_key().to_sec1_point(false);
        Self {
            private: URL_SAFE_NO_PAD.encode(raw),
            public: URL_SAFE_NO_PAD.encode(point.as_bytes()),
        }
    }

    /// The signing key for VAPID, or `None` when the stored private key is
    /// malformed.
    pub fn signing_key(&self) -> Option<ES256KeyPair> {
        let raw = URL_SAFE_NO_PAD.decode(&self.private).ok()?;
        ES256KeyPair::from_bytes(&raw).ok()
    }
}

/// Loads the key pair, or makes and stores one when there is none. A pair that can't be read
/// is an error and is not replaced: every device would silently stop getting reminders.
pub async fn load_or_create(storage: &Storage) -> Result<VapidKeys, StorageError> {
    if let Some(keys) = storage.read(|tx| tx.get(&KEYS, KEYS_ID)).await? {
        return Ok(keys);
    }
    storage
        .write(|tx| {
            // Another start may have been first.
            if let Some(keys) = tx.get(&KEYS, KEYS_ID)? {
                return Ok(keys);
            }
            let keys = VapidKeys::generate();
            tx.put(&KEYS, KEYS_ID, &keys)?;
            leptos::logging::log!("VAPID key pair generated");
            Ok(keys)
        })
        .await
}
