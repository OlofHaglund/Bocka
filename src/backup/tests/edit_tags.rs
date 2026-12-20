//! Backups after renaming and deleting tags (TA004): the new names and what is left of
//! the views, events and templates survive an export and a restore unchanged.

use sqlx::PgPool;

use super::*;
use crate::tasks::tag_edit::{delete_tag, rename_tag, tag_usage};

/// TA004: rename one tag and delete the others of the rich fixture; after each change the
/// export restores, and the export after that is the same.
#[sqlx::test]
async fn a_backup_after_renaming_and_deleting_round_trips(pool: PgPool) {
    let (router, token) = owner(&pool).await;
    let reply = restore(&router, Restore::new(&token, bytes(&rich()))).await;
    assert!(reply.location().starts_with("/settings?notice=restored"));
    let tags: Vec<String> =
        sqlx::query_scalar("SELECT public_id::text FROM tags ORDER BY length(name), name")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert!(tags.len() > 1);
    for (i, tag) in tags.iter().enumerate() {
        if i == 0 {
            rename_tag(&pool, tag, "Renamed").await.unwrap();
        } else if let Ok(usage) = tag_usage(&pool, tag).await {
            let confirmed: Vec<String> = usage
                .sub_tags
                .into_iter()
                .map(|sub| sub.id)
                .chain(usage.deleted.into_iter().map(|user| user.id))
                .collect();
            delete_tag(&pool, tag, &confirmed.join(" ")).await.unwrap();
        }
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
