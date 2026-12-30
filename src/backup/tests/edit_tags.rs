//! Backups after renaming and deleting tags (TA004): the new names and what is left of
//! the views, events and templates survive an export and a restore unchanged.

use crate::storage::file::Storage;

use super::*;

/// TA004: rename one tag and delete the others of the rich fixture; after each change the
/// export restores, and the export after that is the same.
#[tokio::test]
async fn a_backup_after_renaming_and_deleting_round_trips() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    let reply = restore(&router, Restore::new(&token, bytes(&rich()))).await;
    assert!(reply.location().starts_with("/settings?notice=restored"));
    let mut names = data::tag_names(&storage).await;
    names.sort_by_key(|name| (name.chars().count(), name.clone()));
    let mut tags = Vec::new();
    for name in &names {
        tags.push(data::tag_handle(&storage, name).await);
    }
    assert!(tags.len() > 1);
    for (i, tag) in tags.iter().enumerate() {
        data::change_at(&storage, clock::now() / SECOND, |book, now| {
            if i == 0 {
                book.rename_tag(tag, "Renamed").unwrap();
            } else if let Ok(usage) = book.tag_usage(tag) {
                let sub_tags = usage.sub_tags.into_iter().map(|sub| sub.id);
                let users = usage.deleted.into_iter().map(|user| user.id);
                let confirmed: Vec<String> = sub_tags.chain(users).collect();
                book.delete_tag(tag, &confirmed.join(" "), now).unwrap();
            }
        })
        .await;
        let first = exported(&router, &token).await;
        assert!(first["tags"].to_string().contains("\"Renamed\""));
        let reply = restore(&router, Restore::new(&token, bytes(&first))).await;
        assert!(
            reply.location().starts_with("/settings?notice=restored"),
            "{i}: {}",
            reply.location()
        );
        assert_eq!(exported(&router, &token).await, first, "{i}");
    }
}
