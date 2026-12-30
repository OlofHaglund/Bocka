//! TK009 in backups (`design/subtasks.md` "Backup and templates",
//! `design/backup-format.md`): a task's optional `parent` is exported and
//! restored (in any file order); a file with a self parent, a cycle, two levels,
//! 51 subtasks, a recurring subtask or an unknown or malformed parent is refused
//! with the app's code at its position, and nothing changes.

use crate::storage::file::Storage;
use serde_json::{Value, json};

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

/// Task record `n` with the parent task record `parent` (by number).
fn child(n: u32, title: &str, parent: u32) -> Value {
    let mut t = task(n, title);
    set(&mut t, "parent", json!(id(100 + parent)));
    t
}

/// (title, parent title) of every task, sorted by title.
async fn links(storage: &Storage) -> Vec<(String, Option<String>)> {
    data::look(storage, |book| {
        let parent = |id: &str| book.tasks.get(id).map(|task| task.title.clone());
        let tasks = book.tasks.iter();
        let mut links: Vec<_> = tasks
            .map(|(_, task)| (task.title.clone(), task.parent.as_deref().and_then(parent)))
            .collect();
        links.sort();
        links
    })
    .await
}

/// TK009: a file whose subtasks come before their parent restores with the
/// links; the export carries `parent` (the parent's id) only on subtasks; export,
/// restore, export is stable.
#[tokio::test]
async fn parents_round_trip_in_any_order() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    let f = file(
        vec![],
        vec![
            child(2, "kid-a", 1),
            task(1, "parent"),
            child(3, "kid-b", 1),
        ],
        vec![],
        vec![],
    );
    assert_eq!(check_error(&f), None);
    let reply = restore(&router, Restore::new(&token, bytes(&f))).await;
    assert!(
        reply.location().starts_with("/settings?notice=restored"),
        "{}",
        reply.location()
    );
    assert_eq!(
        links(&storage).await,
        [
            ("kid-a".into(), Some("parent".into())),
            ("kid-b".into(), Some("parent".into())),
            ("parent".into(), None),
        ]
    );
    let first = exported(&router, &token).await;
    for t in first["tasks"].as_array().unwrap() {
        let parent = t.as_object().unwrap().get("parent");
        if t["title"] == "parent" {
            assert!(parent.is_none(), "no parent key on a task without one: {t}");
        } else {
            assert_eq!(parent, Some(&json!(id(101))), "{t}");
        }
    }
    let reply = restore(&router, Restore::new(&token, bytes(&first))).await;
    assert!(reply.location().starts_with("/settings?notice=restored"));
    assert_eq!(exported(&router, &token).await, first);
}

/// TK009-A1, A3: broken parents are refused with their code at their position
/// by the checker and by the restore, and nothing changes.
#[tokio::test]
async fn broken_parents_are_refused_at_their_position() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    let reply = restore(&router, Restore::new(&token, bytes(&small()))).await;
    assert!(reply.location().starts_with("/settings?notice=restored"));
    let before = exported(&router, &token).await;

    let mut recurring_kid = child(2, "kid", 1);
    set(&mut recurring_kid, "due_date", json!("2026-11-09"));
    set(
        &mut recurring_kid,
        "recurrence",
        rule("weekly", None, None, Some(1), None, None, "2026-11-09"),
    );
    // Twice the limit of the app (APP010).
    let mut too_many = vec![task(1, "parent")];
    too_many.extend((0..101).map(|i| child(200 + i, &format!("kid {i}"), 1)));
    let cases: Vec<(&str, Vec<Value>, &str, &str)> = vec![
        (
            "self",
            vec![task(9, "x"), child(1, "self", 1)],
            "subtask_self",
            "tasks[1]",
        ),
        (
            "cycle",
            vec![child(1, "a", 2), child(2, "b", 1)],
            "subtask_depth",
            "tasks[0]",
        ),
        (
            "two levels",
            vec![task(1, "top"), child(2, "mid", 1), child(3, "low", 2)],
            "subtask_depth",
            "tasks[1]",
        ),
        (
            "three cycle",
            vec![child(1, "a", 3), child(2, "b", 1), child(3, "c", 2)],
            "subtask_depth",
            "tasks[0]",
        ),
        ("101", too_many, "subtask_limit", "tasks[101]"),
        (
            "recurring",
            vec![task(1, "parent"), recurring_kid],
            "subtask_recur",
            "tasks[1]",
        ),
        (
            "unknown",
            vec![task(1, "x"), child(2, "orphan", 77)],
            "backup_refs",
            "tasks[1]",
        ),
    ];
    for (name, tasks, want, at) in cases {
        let f = file(vec![], tasks, vec![], vec![]);
        assert_eq!(
            check_error(&f),
            Some((want.to_owned(), at.to_owned())),
            "{name}"
        );
        let reply = restore(&router, Restore::new(&token, bytes(&f))).await;
        assert_eq!(error_code(&reply), want, "{name}");
        assert_eq!(exported(&router, &token).await, before, "{name}");
    }
    // Malformed parent values (a number is a type error of the file, without a
    // position; the strings are `backup_refs` at the task).
    for bad in [
        json!("1"),
        json!("abc"),
        json!(1),
        json!(id(1).to_uppercase() + "x"),
    ] {
        let mut t = task(2, "kid");
        set(&mut t, "parent", bad.clone());
        let f = file(vec![], vec![task(1, "x"), t], vec![], vec![]);
        let err = check_error(&f).expect("refused");
        if bad.is_string() {
            assert_eq!(
                err,
                ("backup_refs".to_owned(), "tasks[1]".to_owned()),
                "{bad}"
            );
        }
        let reply = restore(&router, Restore::new(&token, bytes(&f))).await;
        assert!(error_code(&reply).starts_with("backup_"), "{bad}");
        assert_eq!(exported(&router, &token).await, before, "{bad}");
    }
}

/// TK009: 50 subtasks of one parent and `null` as parent restore.
#[tokio::test]
async fn fifty_subtasks_and_null_parent_restore() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    let mut tasks = vec![task(1, "parent")];
    tasks.extend((0..50).map(|i| child(200 + i, &format!("kid {i}"), 1)));
    let mut plain = task(2, "plain");
    set(&mut plain, "parent", Value::Null);
    tasks.push(plain);
    let f = file(vec![], tasks, vec![], vec![]);
    assert_eq!(check_error(&f), None);
    let reply = restore(&router, Restore::new(&token, bytes(&f))).await;
    assert!(
        reply.location().starts_with("/settings?notice=restored"),
        "{}",
        reply.location()
    );
    let kids = data::tasks(&storage).await;
    let kids = kids.iter().filter(|(_, task)| task.parent == Some(id(101)));
    assert_eq!(kids.count(), 50);
}
