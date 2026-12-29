//! The real Web Push path (TK006): stored VAPID keys, signing and encryption, without
//! the [`RecordingPush`] fake. An upgrade of `web-push-native` must keep stored keys
//! and subscriptions working, or every device silently stops getting notifications.
//!
//! [`WebPushSender`] gives no access to the request it builds (its endpoint
//! allow-list and TLS leave no way to a local server), so [`build_request`] repeats
//! the library calls of `sender.rs`; keep the two alike. Nothing here uses the network.

use axum::http::Uri;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use web_push_native::{
    Auth, WebPushBuilder, decrypt,
    jwt_simple::prelude::{
        Audiences, ECDSAP256PublicKeyLike, ES256KeyPair, ES256PublicKey, NoCustomClaims,
    },
    p256::{PublicKey, SecretKey},
};

use super::*;
use crate::reminders::sender::{
    DEFAULT_CONTACT, MESSAGE_TTL, PushSender, SendError, WebPushSender,
};

/// TEST-ONLY key pair, never used by an instance: made by web-push-native 0.5.0
/// (jwt-simple 0.12, p256 0.13) in the stored format.
const OLD_PRIVATE: &str = "JkpuU4vfVB_TTXM8nT6NopQMfrWysAGuunQ19XtgpV0";
/// The public half of [`OLD_PRIVATE`].
const OLD_PUBLIC: &str =
    "BGzIdJJurL_FeAHIiNSt3BrIbj0_uVjczIKKuGxsiW3N2BeCX4XATgZ69PQmxqdOVkWY0jI0eDxvrbyMnZFQtjo";

/// The receiver ("user agent") of the published example in RFC 8291, section 5.
const UA_PRIVATE: &str = "q1dXpw3UpT5VOmu_cf_v6ih07Aems3njxI-JWgLcM94";
/// The receiver's `p256dh`.
const UA_PUBLIC: &str =
    "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4";
/// The receiver's `auth`.
const UA_AUTH: &str = "BTBZMqHH6r4Tts7J_aSIgg";
/// The encrypted message of that example.
const RFC_BODY: &str = "DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A_yl95bQpu6cVPTpK4Mqgkf1CXztLVBSt2Ks3oZwbuwXPXLWyouBWLVWGNWQexSgSxsj_Qulcy4a-fN";

/// Decodes base64url without padding.
fn raw(text: &str) -> Vec<u8> {
    URL_SAFE_NO_PAD.decode(text).unwrap()
}

/// Puts a key pair into the instance as if an earlier version had stored it.
async fn store_pair(storage: &Storage, private: &str, public: &str) {
    let pair = serde_json::json!({ "private": private, "public": public }).to_string();
    change_stored(storage, move |tx| {
        tx.put_text(keys::KEYS.name(), keys::KEYS_ID, &pair)
    })
    .await;
}

/// The stored key pair, private half first.
async fn stored_pair(storage: &Storage) -> (String, String) {
    let text = stored_texts(storage, &keys::KEYS).await.remove(0).1;
    let pair: serde_json::Value = serde_json::from_str(&text).unwrap();
    let half = |name: &str| pair[name].as_str().unwrap().to_owned();
    (half("private"), half("public"))
}

/// The public half of a signing key in the stored format.
fn public_of(key: &ES256KeyPair) -> String {
    URL_SAFE_NO_PAD.encode(key.public_key().public_key().to_bytes_uncompressed())
}

/// Builds the request like `WebPushSender::send` does, for the RFC 8291 receiver.
fn build_request(key: &ES256KeyPair, endpoint: &str, payload: &str) -> reqwest::Request {
    let uri: Uri = endpoint.parse().unwrap();
    let point = PublicKey::from_sec1_bytes(&raw(UA_PUBLIC)).unwrap();
    let mut auth = Auth::default();
    auth.copy_from_slice(&raw(UA_AUTH));
    let request = WebPushBuilder::new(uri, point, auth)
        .with_valid_duration(MESSAGE_TTL)
        .with_vapid(key, DEFAULT_CONTACT)
        .build(payload)
        .unwrap();
    reqwest::Request::try_from(request).unwrap()
}

/// Decrypts a message body with the receiver's keys.
fn open(body: &[u8]) -> Vec<u8> {
    let mut auth = Auth::default();
    auth.copy_from_slice(&raw(UA_AUTH));
    let secret = SecretKey::from_slice(&raw(UA_PRIVATE)).unwrap();
    decrypt(body.to_vec(), &secret, &auth).unwrap()
}

/// A key pair stored by the old version is kept as it is and still signs as the
/// public key the browsers subscribed with.
#[tokio::test]
async fn a_key_pair_of_the_old_version_still_works() {
    let storage = Storage::in_memory();
    store_pair(&storage, OLD_PRIVATE, OLD_PUBLIC).await;
    let keys = keys::load_or_create_stored(&storage).await.unwrap();
    assert_eq!(keys.public, OLD_PUBLIC);
    assert_eq!(
        stored_pair(&storage).await,
        (OLD_PRIVATE.to_owned(), OLD_PUBLIC.to_owned())
    );
    let key = keys.signing_key().unwrap();
    assert_eq!(public_of(&key), OLD_PUBLIC);
    assert_eq!(key.to_bytes(), raw(OLD_PRIVATE));
    assert!(WebPushSender::new(&keys, None).is_ok());
}

/// A new key pair has the stored format: a 32-byte private key and the matching
/// 65-byte uncompressed public point.
#[tokio::test]
async fn a_new_key_pair_has_the_stored_format() {
    let storage = Storage::in_memory();
    let keys = keys::load_or_create_stored(&storage).await.unwrap();
    let (private, public) = stored_pair(&storage).await;
    assert_eq!(raw(&private).len(), 32);
    assert_eq!((raw(&public).len(), raw(&public)[0]), (65, 4));
    assert_eq!(public_of(&keys.signing_key().unwrap()), public);
}

/// The request carries a VAPID token that verifies with the stored public key, and
/// the headers a push service needs.
#[tokio::test]
async fn the_request_is_signed_with_the_stored_key() {
    let storage = Storage::in_memory();
    store_pair(&storage, OLD_PRIVATE, OLD_PUBLIC).await;
    let key = keys::load_or_create_stored(&storage)
        .await
        .unwrap()
        .signing_key()
        .unwrap();
    for (endpoint, origin) in [
        (
            "https://fcm.googleapis.com/fcm/send/abc:d?e=f",
            "https://fcm.googleapis.com",
        ),
        (
            "https://updates.push.services.mozilla.com/wpush/v2/x",
            "https://updates.push.services.mozilla.com",
        ),
    ] {
        let request = build_request(&key, endpoint, "{}");
        assert_eq!(request.method(), "POST");
        assert_eq!(request.url().as_str(), endpoint);
        let header = |name: &str| request.headers()[name].to_str().unwrap();
        assert_eq!(header("content-encoding"), "aes128gcm");
        assert_eq!(header("ttl"), MESSAGE_TTL.as_secs().to_string());

        let (token, k) = header("authorization")
            .strip_prefix("vapid t=")
            .and_then(|rest| rest.split_once(", k="))
            .expect("vapid t=..., k=...");
        assert_eq!(k, OLD_PUBLIC);
        let claims = ES256PublicKey::from_bytes(&raw(OLD_PUBLIC))
            .unwrap()
            .verify_token::<NoCustomClaims>(token, None)
            .unwrap();
        assert!(
            matches!(&claims.audiences, Some(Audiences::AsString(aud)) if aud == origin),
            "{:?}",
            claims.audiences
        );
        assert_eq!(claims.subject.as_deref(), Some(DEFAULT_CONTACT));
        let valid = claims.expires_at.unwrap() - claims.issued_at.unwrap();
        assert!(valid.as_secs() > 0 && valid.as_secs() < 24 * 60 * 60);

        // Another key does not verify it.
        assert!(
            ES256KeyPair::generate()
                .public_key()
                .verify_token::<NoCustomClaims>(token, None)
                .is_err()
        );
    }
}

/// The body decrypts with the receiver's keys to the exact payload. The published
/// RFC 8291 message is opened first, so `decrypt` itself follows the standard and is
/// not merely the mirror image of the encryption.
#[test]
fn the_body_decrypts_to_the_payload() {
    assert_eq!(
        open(&raw(RFC_BODY)),
        b"When I grow up, I want to be a watermelon"
    );
    let key = ES256KeyPair::generate();
    let payload = r#"{"title":"Köp mjölk 🥛","count":2}"#;
    let body = |r: reqwest::Request| r.body().unwrap().as_bytes().unwrap().to_vec();
    let first = body(build_request(&key, &endpoint(1), payload));
    let second = body(build_request(&key, &endpoint(1), payload));
    assert_eq!(open(&first), payload.as_bytes());
    assert_eq!(open(&second), payload.as_bytes());
    // Salt and sender key are fresh for every message.
    assert_ne!(first[..16], second[..16]);
    assert_ne!(first[21..86], second[21..86]);
}

/// The real sender refuses malformed subscription keys before any request is made,
/// also when they were changed in the storage.
#[tokio::test]
async fn the_real_sender_refuses_malformed_subscription_keys() {
    let storage = Storage::in_memory();
    let keys = keys::load_or_create_stored(&storage).await.unwrap();
    let sender = WebPushSender::new(&keys, None).unwrap();
    let zeros = |n: usize| URL_SAFE_NO_PAD.encode(vec![0u8; n]);
    let off_curve = URL_SAFE_NO_PAD.encode([4u8; 65]);
    let long_auth = zeros(17);
    let short_auth = zeros(15);
    for (p256dh, auth) in [
        ("", UA_AUTH),
        ("not base64 !!", UA_AUTH),
        // A single zero byte is the SEC1 form of the point at infinity.
        ("AA", UA_AUTH),
        (zeros(65).as_str(), UA_AUTH),
        (off_curve.as_str(), UA_AUTH),
        (&UA_PUBLIC[..80], UA_AUTH),
        (UA_PUBLIC, ""),
        (UA_PUBLIC, "!!!!"),
        (UA_PUBLIC, &short_auth),
        (UA_PUBLIC, &long_auth),
    ] {
        let subscription = store::Subscription {
            endpoint: "https://bocka-test.invalid.push.apple.com/x".into(),
            p256dh: p256dh.into(),
            auth: auth.into(),
        };
        assert_eq!(
            sender.send(&subscription, "{}").await,
            Err(SendError::Refused),
            "{p256dh:?} {auth:?}"
        );
    }
}

/// A malformed stored private key is an error for the sender, never a panic, and is
/// not silently replaced (that would cut off every subscribed device).
#[tokio::test]
async fn a_malformed_stored_private_key_is_an_error() {
    let storage = Storage::in_memory();
    let padded = format!("{OLD_PRIVATE}=");
    let bytes = |byte: u8, n: usize| URL_SAFE_NO_PAD.encode(vec![byte; n]);
    for private in [
        String::new(),
        "not base64 !!".into(),
        padded,
        bytes(1, 1),
        bytes(1, 31),
        bytes(1, 33),
        bytes(1, 65),
        // Zero and a number above the group order are not valid scalars.
        bytes(0, 32),
        bytes(0xff, 32),
    ] {
        store_pair(&storage, &private, OLD_PUBLIC).await;
        let keys = keys::load_or_create_stored(&storage).await.unwrap();
        assert!(keys.signing_key().is_none(), "{private:?} accepted");
        assert!(WebPushSender::new(&keys, None).is_err());
        assert_eq!(stored_pair(&storage).await.0, private);
    }
}
