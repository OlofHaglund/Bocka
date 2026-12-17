//! TA003 in backups (`design/tags.md` "Sub tags", `design/backup-format.md`): tag
//! names with `/` are exported and restored; a restore creates the missing
//! ancestors of a sub tag (counted against the 100 tags); names that break the
//! sub-tag rules are refused with the app's codes at their position, and nothing
//! changes.

use serde_json::{Value, json};
use sqlx::PgPool;

use super::*;
use crate::backup::{check::check, format};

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
async fn tag_rows(pool: &PgPool) -> Vec<(String, Option<String>)> {
    sqlx::query_as(
        "SELECT g.name, p.name FROM tags g LEFT JOIN tags p ON p.id = g.parent_id
          ORDER BY g.name_key",
    )
    .fetch_all(pool)
    .await
    .unwrap()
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
#[sqlx::test]
async fn missing_ancestors_are_created(pool: PgPool) {
    let (router, token) = owner(&pool).await;
    let reply = restore(&router, Restore::new(&token, bytes(&with_tags(&["a/b"])))).await;
    assert!(
        reply.location().starts_with("/settings?notice=restored"),
        "{}",
        reply.location()
    );
    assert_eq!(
        tag_rows(&pool).await,
        [("a".into(), None), ("a/b".into(), Some("a".into()))]
    );
    let linked: Vec<String> = sqlx::query_scalar(
        "SELECT g.name FROM task_tags tt JOIN tags g ON g.id = tt.tag_id ORDER BY g.name",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(linked, ["a/b"]);
    // The sub tag keeps its id from the file.
    let kept: String = sqlx::query_scalar("SELECT public_id::text FROM tags WHERE name = 'a/b'")
        .fetch_one(&pool)
        .await
        .unwrap();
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
/// with the sub tag's spelling (AS-67); an ancestor in the file of another case
/// is reused, whatever the order in the file; two sub tags of one missing parent
/// share it.
#[sqlx::test]
async fn ancestors_from_the_file_and_created_ones(pool: PgPool) {
    let (router, token) = owner(&pool).await;
    let reply = restore(
        &router,
        Restore::new(&token, bytes(&with_tags(&["Trip/Day1/Morning"]))),
    )
    .await;
    assert!(reply.location().starts_with("/settings?notice=restored"));
    assert_eq!(
        tag_rows(&pool).await,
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
        tag_rows(&pool).await,
        [
            ("A".into(), None),
            ("A/B".into(), Some("A".into())),
            ("a/b/c".into(), Some("A/B".into())),
        ]
    );
    let ids: Vec<String> = sqlx::query_scalar("SELECT public_id::text FROM tags ORDER BY name_key")
        .fetch_all(&pool)
        .await
        .unwrap();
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
    let rows = tag_rows(&pool).await;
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
#[sqlx::test]
async fn broken_sub_tag_names_are_refused_at_their_position(pool: PgPool) {
    let (router, token) = owner(&pool).await;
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

/// TA003-A1: the ancestors a restore creates count against the 100 tags: 99
/// main tags plus `x/y` without `x` is `tag_limit`; 98 plus `x/y` fits (100).
#[sqlx::test]
async fn created_ancestors_count_against_the_tag_limit(pool: PgPool) {
    let (router, token) = owner(&pool).await;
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
    let over = make(99);
    assert_eq!(
        check_error(&over).map(|e| e.0),
        Some("tag_limit".to_owned())
    );
    let reply = restore(&router, Restore::new(&token, bytes(&over))).await;
    assert_eq!(error_code(&reply), "tag_limit");
    assert_eq!(exported(&router, &token).await, before);
    // Several sub tags of one missing parent count it once.
    let mut tags: Vec<Value> = (0..97).map(|i| tag_n(1000 + i, &format!("t{i}"))).collect();
    tags.push(tag_n(5000, "x/y"));
    tags.push(tag_n(5001, "x/z"));
    let shared = file(tags, vec![], vec![], vec![]);
    assert_eq!(check_error(&shared), None);
    let fits = make(98);
    assert_eq!(check_error(&fits), None);
    let reply = restore(&router, Restore::new(&token, bytes(&fits))).await;
    assert!(
        reply.location().starts_with("/settings?notice=restored"),
        "{}",
        reply.location()
    );
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM tags")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 100);
}

/// TA003: after a restore, the view of a restored main tag includes the tasks of
/// its sub tags (the restored `parent_id` and keys work with the matching).
#[sqlx::test]
async fn restored_sub_tags_match_in_the_parent_view(pool: PgPool) {
    let (router, token) = owner(&pool).await;
    let tags = vec![tag(1, "a"), tag(2, "a/b"), tag(3, "ab")];
    let mut t1 = task(1, "SUB-TASK");
    set(&mut t1, "tags", json!([id(2)]));
    let mut t2 = task(2, "OTHER-TASK");
    set(&mut t2, "tags", json!([id(3)]));
    let f = file(tags, vec![t1, t2], vec![], vec![]);
    let reply = restore(&router, Restore::new(&token, bytes(&f))).await;
    assert!(reply.location().starts_with("/settings?notice=restored"));
    let l = crate::tasks::list::list(&pool, crate::tasks::views::View::Tag(id(1)), "UTC", None)
        .await
        .unwrap();
    let titles: Vec<&str> = l.active.iter().map(|t| t.title.as_str()).collect();
    assert_eq!(titles, ["SUB-TASK"]);
    let subs: Vec<&str> = l.sub_tags.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(subs, ["a/b"]);
}
