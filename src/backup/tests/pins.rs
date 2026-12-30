//! Pins in backups (VL004, `design/backup-format.md` `pinned_at`): a round trip keeps
//! them and their order, a file without the field restores none, and a bad value is
//! refused with its position and changes nothing (VL004-A4).

use crate::storage::file::Storage;
use serde_json::{Value, json};

use super::*;

/// The lists whose records may have `pinned_at`.
const LISTS: [&str; 3] = ["tags", "views", "events"];

/// The rich file with the first tag, view and event pinned: the event first, then
/// the tag (a microsecond later), then the view.
fn pinned_file() -> Value {
    let mut file = rich();
    for (list, at) in [
        ("events", "2026-03-01T10:00:00.000001Z"),
        ("tags", "2026-03-01T10:00:00.000002Z"),
        ("views", "2026-03-02T10:00:00Z"),
    ] {
        set(&mut file[list][0], "pinned_at", json!(at));
    }
    file
}

/// The ids of the pinned tags, views and events, in pin order.
async fn pins(storage: &Storage) -> Vec<String> {
    data::look(storage, |book| {
        let views = book.views.iter().map(|(id, view)| (view.pinned_at, id));
        let events = book.events.iter().map(|(id, event)| (event.pinned_at, id));
        let tags = book.tags.iter().map(|(id, tag)| (tag.pinned_at, id));
        let mut pins: Vec<_> = views.chain(events).chain(tags).collect();
        pins.retain(|(at, _)| at.is_some());
        pins.sort();
        pins.into_iter().map(|(_, id)| id.to_owned()).collect()
    })
    .await
}

/// Restores `file`, which must succeed.
async fn restore_ok(router: &axum::Router, token: &str, file: &Value) {
    let reply = restore(router, Restore::new(token, bytes(file))).await;
    let location = reply.location();
    assert!(
        location.starts_with("/settings?notice=restored"),
        "{location}"
    );
}

/// VL004: restore and export keep the pins to the microsecond, so also their order;
/// only pinned records have the field.
#[tokio::test]
async fn pins_and_their_order_survive_a_round_trip() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    let file = pinned_file();
    restore_ok(&router, &token, &file).await;
    let want: Vec<&str> = ["events", "tags", "views"]
        .iter()
        .map(|list| file[*list][0]["id"].as_str().unwrap())
        .collect();
    assert_eq!(pins(&storage).await, want);
    let first = exported(&router, &token).await;
    let fields = |list: &str| {
        let records = first[list].as_array().unwrap();
        records
            .iter()
            .filter(|r| r.get("pinned_at").is_some())
            .count()
    };
    assert_eq!(LISTS.map(fields), [1, 1, 1]);
    restore_ok(&router, &token, &first).await;
    assert_eq!(pins(&storage).await, want);
    for list in LISTS {
        assert_eq!(exported(&router, &token).await[list], first[list], "{list}");
    }
}

/// VL004: a file without `pinned_at` (an older one), or with `null`, restores without
/// pins, also over pinned entries.
#[tokio::test]
async fn a_file_without_pins_restores_none() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    let mut nulls = rich();
    for list in LISTS {
        set(&mut nulls[list][0], "pinned_at", Value::Null);
    }
    for file in [rich(), nulls] {
        restore_ok(&router, &token, &pinned_file()).await;
        assert_eq!(pins(&storage).await.len(), 3);
        restore_ok(&router, &token, &file).await;
        assert!(pins(&storage).await.is_empty());
    }
}

/// VL004-A4: a `pinned_at` that is no instant, or more than a day ahead, is refused
/// in every list, and the stored data stays as it was.
#[tokio::test]
async fn a_bad_pin_is_refused_and_changes_nothing() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    restore_ok(&router, &token, &pinned_file()).await;
    let state = async || {
        let now = exported(&router, &token).await;
        (
            ["tasks", "tags", "views", "events"].map(|l| now[l].clone()),
            kept(&storage).await,
        )
    };
    let before = state().await;
    for list in LISTS {
        for bad in [
            "",
            "yesterday",
            "infinity",
            "2026-03-01",
            "2026-02-30T10:00:00Z",
            "2026-03-01T10:00:00Z'; DROP TABLE tags; --",
            "2026-03-01T10:00:00Z\0",
            "9999-12-31T23:59:59Z",
        ] {
            let mut file = rich();
            set(&mut file[list][0], "pinned_at", json!(bad));
            let reply = restore(&router, Restore::new(&token, bytes(&file))).await;
            let code = error_code(&reply);
            assert!(code.starts_with("backup_values"), "{list} {bad:?}: {code}");
        }
        let mut file = rich();
        set(&mut file[list][0], "pinned_at", json!(5));
        let reply = restore(&router, Restore::new(&token, bytes(&file))).await;
        assert!(
            error_code(&reply).starts_with("backup_"),
            "{list}: a number"
        );
    }
    assert_eq!(state().await, before);
}
