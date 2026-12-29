//! The key pair for push in the storage without SQL (APP010, `design/storage.md`): one pair for
//! good, never replaced and never shown.

use web_push_native::{
    jwt_simple::algorithms::{ECDSAP256KeyPairLike, ECDSAP256PublicKeyLike},
    p256::PublicKey,
};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};

use crate::{
    reminders::keys::{KEYS, KEYS_ID, VapidKeys, load_or_create_stored},
    storage::{Read, ReadText, StorageError, Write, WriteText, file::Storage, memory::Memory},
};

/// The pair of the private number 1, which protects nothing: its public half is the base point
/// of the curve P-256.
const STORED: &str = r#"{"private":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAE","public":"BGsX0fLhLEJH-Lzm5WOkQPJ3A32BLeszoPShOUXYmMKWT-NC4v4af5uO5-tKfA-eFivOM1drMV7Oy7ZAaDe_UfU"}"#;

/// The stored text of the pair.
async fn stored(storage: &Storage) -> Option<String> {
    let text = |tx: &crate::storage::file::Reading| tx.get_text("push_keys", "vapid");
    storage.read(text).await.unwrap()
}

/// The first start makes a pair, and every later one gets the same.
#[tokio::test]
async fn the_pair_is_made_once() {
    let storage = Storage::in_memory();
    assert_eq!(stored(&storage).await, None);
    let first = load_or_create_stored(&storage).await.unwrap();
    let text = stored(&storage).await.unwrap();
    let again = load_or_create_stored(&storage).await.unwrap();
    assert_eq!(first.public, again.public);
    assert_eq!(stored(&storage).await.unwrap(), text);
    let other = load_or_create_stored(&Storage::in_memory()).await.unwrap();
    assert_ne!(first.public, other.public);
}

/// Starts at the same time all get the one pair that is stored.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn simultaneous_starts_get_the_same_pair() {
    for _ in 0..20 {
        let storage = Storage::in_memory();
        let starts = [(); 4].map(|()| {
            let storage = storage.clone();
            tokio::spawn(async move { load_or_create_stored(&storage).await.unwrap().public })
        });
        let mut found = Vec::new();
        for start in starts {
            found.push(start.await.unwrap());
        }
        let text = stored(&storage).await.unwrap();
        for public in found {
            assert!(text.contains(&public));
        }
    }
}

/// A pair that can't be read is an error that quotes nothing, and stays as it is.
#[tokio::test]
async fn an_unreadable_pair_is_not_replaced() {
    for wrong in ["", "secret", r#"{"private":"secret"}"#, r#"{"public":"x"}"#] {
        let storage = Storage::in_memory();
        let put =
            move |tx: &mut crate::storage::file::Writing| tx.put_text("push_keys", "vapid", wrong);
        storage.write(put).await.unwrap();
        for _ in 0..2 {
            let error = load_or_create_stored(&storage).await.unwrap_err();
            assert!(matches!(error, StorageError::Corrupt("push_keys")));
            assert!(!format!("{error} {error:?}").contains("secret"));
        }
        assert_eq!(stored(&storage).await.as_deref(), Some(wrong));
    }
}

/// The new pair signs, and its public half, which the browsers get, belongs to it.
#[tokio::test]
async fn the_new_pair_can_sign() {
    let storage = Storage::in_memory();
    load_or_create_stored(&storage).await.unwrap();
    // As the next start reads it.
    let keys = load_or_create_stored(&storage).await.unwrap();
    assert_can_sign(&keys);
}

/// Checks that the signing key fits the public half, which is an uncompressed point.
fn assert_can_sign(keys: &VapidKeys) {
    let raw = URL_SAFE_NO_PAD.decode(&keys.public).unwrap();
    assert_eq!((raw.len(), raw[0]), (65, 4));
    PublicKey::from_sec1_bytes(&raw).unwrap();
    let pair = keys.signing_key().unwrap();
    let public = pair.key_pair().public_key();
    assert_eq!(public.to_bytes_uncompressed(), raw);
    let claims = web_push_native::jwt_simple::claims::Claims::create(
        web_push_native::jwt_simple::prelude::Duration::from_mins(5),
    );
    let token = pair.sign(claims).unwrap();
    let public = pair.public_key();
    public
        .verify_token::<web_push_native::jwt_simple::claims::NoCustomClaims>(&token, None)
        .unwrap();
}

/// The private half is in no text for the log.
#[tokio::test]
async fn the_private_half_is_never_shown() {
    let storage = Storage::in_memory();
    let keys = load_or_create_stored(&storage).await.unwrap();
    let text: serde_json::Value = serde_json::from_str(&stored(&storage).await.unwrap()).unwrap();
    let private = text["private"].as_str().unwrap();
    assert_eq!(private.len(), 43);
    for shown in [format!("{keys:?}"), format!("{keys:#?}")] {
        assert!(!shown.contains(private));
        assert!(shown.contains("<redacted>") && shown.contains(&keys.public));
    }
}

/// The names of the table, key and fields are part of the data of every instance: a pair that
/// can't be found any more would be replaced.
#[test]
fn the_stored_text_never_changes() {
    assert_eq!((KEYS.name(), KEYS_ID), ("push_keys", "vapid"));
    let mut memory = Memory::default();
    memory.load("push_keys", "vapid".into(), STORED.into());
    let keys = memory.get(&KEYS, KEYS_ID).unwrap().unwrap();
    assert_can_sign(&keys);
    let mut memory = Memory::default();
    memory.put(&KEYS, KEYS_ID, &keys).unwrap();
    let changes = memory.into_changes();
    assert_eq!(
        changes,
        [(("push_keys", "vapid".into()), Some(STORED.into()))]
    );
}
