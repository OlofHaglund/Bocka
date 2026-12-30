//! Sending one push message (TK006): the [`PushSender`] seam, the real Web Push
//! client and a recording fake for tests.
//!
//! The scheduler only sees the trait, so its tests need no network: the fake
//! records what would have been sent and answers with the status code a push
//! service would (201, 404, 410, 500, ...) or with a network failure.

use std::{collections::HashMap, fmt, future::Future, sync::Mutex, time::Duration};

use axum::http::Uri;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use web_push_native::{
    Auth, WebPushBuilder, jwt_simple::algorithms::ES256KeyPair, p256::PublicKey,
};

use super::{endpoint::validate_endpoint, keys::VapidKeys, store::Subscription};

/// Timeout of one push request.
pub const SEND_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a push service keeps an undelivered message (TTL). Also the validity of
/// the VAPID token, which must stay under 24 hours, so a little less than a day.
pub const MESSAGE_TTL: Duration = Duration::from_secs(23 * 60 * 60);
/// Contact in the VAPID token when `VAPID_CONTACT` is not set.
pub const DEFAULT_CONTACT: &str = "mailto:noreply@localhost";

/// Why a push could not be attempted or got no answer. No details are kept: they
/// could contain the endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendError {
    /// The subscription was refused before sending (endpoint or keys not valid).
    Refused,
    /// The request failed or timed out.
    Network,
}

/// Sends one encrypted message to one subscription.
pub trait PushSender: Send + Sync {
    /// Sends `payload` (the JSON text) to `subscription` and returns the HTTP status
    /// of the push service's answer: 201 delivered, 404 and 410 the subscription is
    /// gone, anything else a failure.
    fn send(
        &self,
        subscription: &Subscription,
        payload: &str,
    ) -> impl Future<Output = Result<u16, SendError>> + Send;
}

/// The real sender: aes128gcm encryption and VAPID signing by `web-push-native`,
/// HTTP by `reqwest` without redirects and with a 10-second timeout.
pub struct WebPushSender {
    /// HTTP client (no redirects, [`SEND_TIMEOUT`]).
    client: reqwest::Client,
    /// The VAPID signing key.
    key: ES256KeyPair,
    /// The `mailto:` or `https:` contact of the VAPID token.
    contact: String,
}

impl fmt::Debug for WebPushSender {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebPushSender")
            .field("key", &"<redacted>")
            .field("contact", &self.contact)
            .finish()
    }
}

impl WebPushSender {
    /// Builds the sender from the stored key pair. `contact` is a `mailto:` or
    /// `https:` URL; `None` or anything else means [`DEFAULT_CONTACT`]. Fails
    /// (with a fixed text) when the key or the HTTP client cannot be prepared.
    pub fn new(keys: &VapidKeys, contact: Option<&str>) -> Result<Self, &'static str> {
        let key = keys.signing_key().ok_or("stored VAPID key is not valid")?;
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(SEND_TIMEOUT)
            .build()
            .map_err(|_| "cannot prepare the push HTTP client")?;
        let contact = contact
            .map(str::trim)
            .filter(|c| c.starts_with("mailto:") || c.starts_with("https://"))
            .unwrap_or(DEFAULT_CONTACT)
            .to_owned();
        Ok(Self {
            client,
            key,
            contact,
        })
    }
}

impl PushSender for WebPushSender {
    async fn send(&self, subscription: &Subscription, payload: &str) -> Result<u16, SendError> {
        // The endpoint is checked again here, so a record changed in the storage
        // still never makes the server call an address outside the allow-list.
        validate_endpoint(&subscription.endpoint).map_err(|_| SendError::Refused)?;
        let uri: Uri = subscription
            .endpoint
            .parse()
            .map_err(|_| SendError::Refused)?;
        let point = URL_SAFE_NO_PAD
            .decode(&subscription.p256dh)
            .ok()
            .and_then(|raw| PublicKey::from_sec1_bytes(&raw).ok())
            .ok_or(SendError::Refused)?;
        let secret = URL_SAFE_NO_PAD
            .decode(&subscription.auth)
            .ok()
            .filter(|raw| raw.len() == 16)
            .ok_or(SendError::Refused)?;
        let mut auth = Auth::default();
        auth.copy_from_slice(&secret);
        let request = WebPushBuilder::new(uri, point, auth)
            .with_valid_duration(MESSAGE_TTL)
            .with_vapid(&self.key, &self.contact)
            .build(payload)
            .map_err(|_| SendError::Refused)?;
        let request = reqwest::Request::try_from(request).map_err(|_| SendError::Refused)?;
        let response = self
            .client
            .execute(request)
            .await
            .map_err(|_| SendError::Network)?;
        Ok(response.status().as_u16())
    }
}

/// One message the [`RecordingPush`] fake was asked to send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SentPush {
    /// The subscription's endpoint.
    pub endpoint: String,
    /// The JSON payload text.
    pub payload: String,
}

/// A fake push service for tests: records every send and answers with a
/// configurable status code (default 201) or a network failure, per endpoint.
#[derive(Debug)]
pub struct RecordingPush {
    /// Everything sent so far, in order.
    sent: Mutex<Vec<SentPush>>,
    /// Answers per endpoint; `None` is a network failure.
    answers: Mutex<HashMap<String, Option<u16>>>,
    /// The answer for endpoints without an entry.
    default_answer: Mutex<Option<u16>>,
}

impl Default for RecordingPush {
    /// A fake that answers 201 to everything.
    fn default() -> Self {
        Self {
            sent: Mutex::new(Vec::new()),
            answers: Mutex::new(HashMap::new()),
            default_answer: Mutex::new(Some(201)),
        }
    }
}

impl RecordingPush {
    /// A fake that answers 201 to everything.
    pub fn new() -> Self {
        Self::default()
    }

    /// A fake that answers `status` to everything.
    pub fn with_status(status: u16) -> Self {
        let fake = Self::default();
        fake.set_default_status(status);
        fake
    }

    /// Changes the answer for endpoints without their own.
    pub fn set_default_status(&self, status: u16) {
        *self.default_answer.lock().expect("fake not poisoned") = Some(status);
    }

    /// Makes `endpoint` answer `status`.
    pub fn set_status(&self, endpoint: &str, status: u16) {
        self.answers
            .lock()
            .expect("fake not poisoned")
            .insert(endpoint.to_owned(), Some(status));
    }

    /// Makes `endpoint` fail like an unreachable server (no answer).
    pub fn set_unreachable(&self, endpoint: &str) {
        self.answers
            .lock()
            .expect("fake not poisoned")
            .insert(endpoint.to_owned(), None);
    }

    /// Everything sent so far, in order.
    pub fn sent(&self) -> Vec<SentPush> {
        self.sent.lock().expect("fake not poisoned").clone()
    }

    /// Forgets what was sent (the answers stay).
    pub fn clear(&self) {
        self.sent.lock().expect("fake not poisoned").clear();
    }
}

impl PushSender for RecordingPush {
    async fn send(&self, subscription: &Subscription, payload: &str) -> Result<u16, SendError> {
        self.sent.lock().expect("fake not poisoned").push(SentPush {
            endpoint: subscription.endpoint.clone(),
            payload: payload.to_owned(),
        });
        let own = self
            .answers
            .lock()
            .expect("fake not poisoned")
            .get(&subscription.endpoint)
            .copied();
        let answer = own.unwrap_or_else(|| *self.default_answer.lock().expect("fake not poisoned"));
        answer.ok_or(SendError::Network)
    }
}
