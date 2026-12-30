//! TA003 in backups (`design/tags.md` "Sub tags", `design/backup-format.md`): tag
//! names with `/` are exported and restored; a restore creates the missing
//! ancestors of a sub tag (counted against the 100 tags); names that break the
//! sub-tag rules are refused with the app's codes at their position, and nothing
//! changes.

use crate::storage::file::Storage;
use serde_json::{Value, json};

use super::*;
use crate::{
    backup::{check::check, format},
    tasks::{
        book::{records::Tag, zone::Zone},
        views::View,
    },
};

/// "Now" for direct calls of the checker: 2030-03-17, after every fixture instant.
const CHECK_NOW: i64 = 1_900_000_000;

/// The checker's error (code, position) for a file, or `None` when it passes.
fn check_error(file: &Value) -> Option<(String, String)> {
    let parsed = match format::parse(&bytes(file)) {
        Ok(parsed) => parsed,
        Err(e) => return Some((e.code.to_owned(), e.at)),
    };
    check(&parsed, CHECK_NOW)
        .err()
        .map(|e| (e.code.to_owned(), e.at))
}

/// (name, parent name) of every tag, sorted by key.
async fn tag_rows(storage: &Storage) -> Vec<(String, Option<String>)> {
    data::look(storage, |book| {
        let tags = book.tags.iter();
        let mut tags: Vec<_> = tags.map(|(id, tag)| (tag.key(), id, tag)).collect();
        tags.sort_by_key(|(key, ..)| key.clone());
        let parent = |id: &str| book.parent_tag(id).map(|parent| parent.name);
        let row = |(_, id, tag): (String, &str, &Tag)| (tag.name.clone(), parent(id));
        tags.into_iter().map(row).collect()
    })
    .await
}

/// A tag record with any number `n` (the shared [`tag`] builds its date from
/// `n`, so it only works for 1 to 9).
fn tag_n(n: u32, name: &str) -> Value {
    let mut t = tag(1, name);
    t["id"] = id(n).into();
    t
}

/// A file whose tags are `names` (ids 1, 2, ...) and one task linked to every
/// tag.
fn with_tags(names: &[&str]) -> Value {
    let tags: Vec<Value> = names
        .iter()
        .enumerate()
        .map(|(i, name)| tag(i as u32 + 1, name))
        .collect();
    let mut t = task(1, "tagged");
    let ids: Vec<String> = (1..=names.len() as u32).map(id).collect();
    set(&mut t, "tags", json!(ids));
    file(tags, vec![t], vec![], vec![])
}

/// TA003-A5: a file with `a/b` and no `a` restores; `a` is created and is the
/// parent of `a/b`; the task has only `a/b`; the export then has both and
/// restores to the same state.
#[tokio::test]
async fn missing_ancestors_are_created() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    let reply = restore(&router, Restore::new(&token, bytes(&with_tags(&["a/b"])))).await;
    assert!(
        reply.location().starts_with("/settings?notice=restored"),
        "{}",
        reply.location()
    );
    assert_eq!(
        tag_rows(&storage).await,
        [("a".into(), None), ("a/b".into(), Some("a".into()))]
    );
    let (task, _) = data::tasks(&storage).await.remove(0);
    let linked = data::names_on(&storage, &task).await;
    assert_eq!(linked, ["a/b"]);
    // The sub tag keeps its id from the file.
    let kept = data::tag_handle(&storage, "a/b").await;
    assert_eq!(kept, id(1));
    // Export, restore, export is stable.
    let first = exported(&router, &token).await;
    let names: Vec<&str> = first["tags"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(names.len(), 2);
    assert!(names.contains(&"a") && names.contains(&"a/b"));
    let reply = restore(&router, Restore::new(&token, bytes(&first))).await;
    assert!(reply.location().starts_with("/settings?notice=restored"));
    assert_eq!(exported(&router, &token).await, first);
}

/// TA003: three levels with only the deepest in the file create both ancestors
/// with the sub tag's spelling; an ancestor in the file of another case
/// is reused, whatever the order in the file; two sub tags of one missing parent
/// share it.
#[tokio::test]
async fn ancestors_from_the_file_and_created_ones() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    let reply = restore(
        &router,
        Restore::new(&token, bytes(&with_tags(&["Trip/Day1/Morning"]))),
    )
    .await;
    assert!(reply.location().starts_with("/settings?notice=restored"));
    assert_eq!(
        tag_rows(&storage).await,
        [
            ("Trip".into(), None),
            ("Trip/Day1".into(), Some("Trip".into())),
            ("Trip/Day1/Morning".into(), Some("Trip/Day1".into())),
        ]
    );
    // The sub tag comes first in the file, its parent (another case) after.
    let reply = restore(
        &router,
        Restore::new(&token, bytes(&with_tags(&["a/b/c", "A/B", "A"]))),
    )
    .await;
    assert!(
        reply.location().starts_with("/settings?notice=restored"),
        "{}",
        reply.location()
    );
    assert_eq!(
        tag_rows(&storage).await,
        [
            ("A".into(), None),
            ("A/B".into(), Some("A".into())),
            ("a/b/c".into(), Some("A/B".into())),
        ]
    );
    let mut ids = Vec::new();
    for (name, _) in tag_rows(&storage).await {
        ids.push(data::tag_handle(&storage, &name).await);
    }
    assert_eq!(
        ids,
        [id(3), id(2), id(1)],
        "every tag of the file keeps its id"
    );
    // Two sub tags of one missing parent: one parent.
    let reply = restore(
        &router,
        Restore::new(&token, bytes(&with_tags(&["x/one", "X/two"]))),
    )
    .await;
    assert!(reply.location().starts_with("/settings?notice=restored"));
    let rows = tag_rows(&storage).await;
    assert_eq!(rows.len(), 3, "{rows:?}");
    assert_eq!(rows[0].1, None);
    assert!(rows[0].0.eq_ignore_ascii_case("x"));
    assert!(
        rows[1..]
            .iter()
            .all(|r| r.1.as_deref() == Some(rows[0].0.as_str()))
    );
}

/// TA003-A1, A2: a file with `a/b/c/d` is refused with `tag_depth` at its
/// position; other broken names give `tag_long` or `tag_name`; nothing changes.
#[tokio::test]
async fn broken_sub_tag_names_are_refused_at_their_position() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    let reply = restore(&router, Restore::new(&token, bytes(&small()))).await;
    assert!(reply.location().starts_with("/settings?notice=restored"));
    let before = exported(&router, &token).await;
    let s31 = format!("a/{}", "s".repeat(31));
    let n61 = format!("{}/{}", "a".repeat(30), "b".repeat(30));
    for (name, want) in [
        ("a/b/c/d", "tag_depth"),
        (s31.as_str(), "tag_long"),
        (n61.as_str(), "tag_long"),
        ("a/", "tag_name"),
        ("/a", "tag_name"),
        ("a//b", "tag_name"),
        ("a\u{2215}b", "tag_name"),
        ("a\u{FF0F}b", "tag_name"),
        ("a/../b", "tag_name"),
    ] {
        let f = with_tags(&["ok", name]);
        assert_eq!(
            check_error(&f),
            Some((want.to_owned(), "tags[1]".to_owned())),
            "{name:?}"
        );
        let reply = restore(&router, Restore::new(&token, bytes(&f))).await;
        assert_eq!(error_code(&reply), want, "{name:?}");
        assert_eq!(exported(&router, &token).await, before, "{name:?}");
    }
    // Two spellings of one sub tag are a duplicate, like main tags.
    let f = with_tags(&["a/b", "A/B"]);
    let err = check_error(&f).expect("duplicate refused");
    assert_eq!(err.1, "tags[1]");
}

/// TA003-A1: the ancestors a restore creates count against the tags a file can have, twice the
/// 100 of the app (APP010): 199 main tags plus `x/y` without `x` is `tag_limit`; 198 plus `x/y`
/// fits (200).
#[tokio::test]
async fn created_ancestors_count_against_the_tag_limit() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    let reply = restore(&router, Restore::new(&token, bytes(&small()))).await;
    assert!(reply.location().starts_with("/settings?notice=restored"));
    let before = exported(&router, &token).await;
    let make = |mains: u32| {
        let mut tags: Vec<Value> = (0..mains)
            .map(|i| tag_n(1000 + i, &format!("t{i}")))
            .collect();
        tags.push(tag_n(5000, "x/y"));
        file(tags, vec![], vec![], vec![])
    };
    let over = make(199);
    assert_eq!(
        check_error(&over).map(|e| e.0),
        Some("tag_limit".to_owned())
    );
    let reply = restore(&router, Restore::new(&token, bytes(&over))).await;
    assert_eq!(error_code(&reply), "tag_limit");
    assert_eq!(exported(&router, &token).await, before);
    // Several sub tags of one missing parent count it once.
    let mut tags: Vec<Value> = (0..197)
        .map(|i| tag_n(1000 + i, &format!("t{i}")))
        .collect();
    tags.push(tag_n(5000, "x/y"));
    tags.push(tag_n(5001, "x/z"));
    let shared = file(tags, vec![], vec![], vec![]);
    assert_eq!(check_error(&shared), None);
    let fits = make(198);
    assert_eq!(check_error(&fits), None);
    let reply = restore(&router, Restore::new(&token, bytes(&fits))).await;
    assert!(
        reply.location().starts_with("/settings?notice=restored"),
        "{}",
        reply.location()
    );

    assert_eq!(data::tags(&storage).await.len(), 200);
}

/// TA003: after a restore, the view of a restored main tag includes the tasks of
/// its sub tags (their names work with the matching).
#[tokio::test]
async fn restored_sub_tags_match_in_the_parent_view() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    let tags = vec![tag(1, "a"), tag(2, "a/b"), tag(3, "ab")];
    let mut t1 = task(1, "SUB-TASK");
    set(&mut t1, "tags", json!([id(2)]));
    let mut t2 = task(2, "OTHER-TASK");
    set(&mut t2, "tags", json!([id(3)]));
    let f = file(tags, vec![t1, t2], vec![], vec![]);
    let reply = restore(&router, Restore::new(&token, bytes(&f))).await;
    assert!(reply.location().starts_with("/settings?notice=restored"));
    let l = data::look(&storage, |book| {
        book.list(&View::Tag(id(1)), Zone::or_utc(None).now())
    })
    .await;
    let titles: Vec<&str> = l.active.iter().map(|t| t.title.as_str()).collect();
    assert_eq!(titles, ["SUB-TASK"]);
    let subs: Vec<&str> = l.sub_tags.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(subs, ["a/b"]);
}
