//! Task actions in backups (TK012, `design/actions.md` "Backup"): they survive a round
//! trip in order and work afterwards, a file without them restores with none, and a
//! hostile one is refused with the dialog's codes while nothing changes (TK012-A5).

use serde_json::{Value, json};
use sqlx::PgPool;

use super::*;
use crate::tasks::service::set_completed;

/// [`small`] with the field `actions` on its task.
fn with_actions(actions: Value) -> Value {
    let mut file = small();
    set(&mut file["tasks"][0], "actions", actions);
    file
}

/// One action of a file.
fn action(text: &str, days: Value) -> Value {
    json!({ "trigger": "completed", "type": "create_task", "text": text, "days": days })
}

/// Restores `file` and returns the notice or the error code.
async fn outcome(router: &Router, token: &str, file: &Value) -> String {
    let reply = restore(router, Restore::new(token, bytes(file))).await;
    error_code(&reply)
}

/// Restores `file`, which must succeed.
async fn restore_ok(router: &Router, token: &str, file: &Value) {
    let notice = outcome(router, token, file).await;
    assert!(notice.starts_with("/settings?notice=restored"), "{notice}");
}

/// TK012: the actions come back in order and run; the list of created tasks is not in
/// the file, so after a restore unchecking leaves them.
#[sqlx::test]
async fn actions_survive_a_round_trip(pool: PgPool) {
    let (router, token) = owner(&pool).await;
    let list = json!([
        action("Dry #Small", json!(1)),
        action("<b>Fold</b>", Value::Null),
        action("Dry #Small", json!(0)),
    ]);
    restore_ok(&router, &token, &with_actions(list.clone())).await;
    let first = exported(&router, &token).await;
    assert_eq!(first["tasks"][0]["actions"], list);
    restore_ok(&router, &token, &first).await;
    assert_eq!(exported(&router, &token).await, first);

    let check = |done| set_completed_at_now(&pool, done);
    check(true).await;
    assert_eq!(task_count(&pool).await, 4);
    let checked = exported(&router, &token).await;
    assert!(!checked.to_string().contains("as_created"));
    let without = checked["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| t.get("actions").is_none())
        .count();
    assert_eq!(without, 3, "left out when empty");
    restore_ok(&router, &token, &checked).await;
    check(false).await;
    assert_eq!(task_count(&pool).await, 4);
    // Only the tasks of the new check are undone.
    check(true).await;
    assert_eq!(task_count(&pool).await, 7);
    check(false).await;
    assert_eq!(task_count(&pool).await, 4);
}

/// Checks or unchecks the task of [`small`].
async fn set_completed_at_now(pool: &PgPool, done: bool) {
    set_completed(pool, &id(101), done, "", "UTC", None)
        .await
        .unwrap();
}

/// Number of tasks.
async fn task_count(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM tasks")
        .fetch_one(pool)
        .await
        .unwrap()
}

/// TK012: an older file without `actions` restores with none, and replaces those that
/// were there; `null`, an empty list, no `days` and 10 actions are fine.
#[sqlx::test]
async fn files_without_actions_restore(pool: PgPool) {
    let (router, token) = owner(&pool).await;
    let no_days = json!({ "trigger": "completed", "type": "create_task", "text": "x" });
    for (file, count) in [
        (with_actions(json!(vec![action("x", json!(365)); 10])), 10),
        (small(), 0),
        (with_actions(json!([no_days])), 1),
        (with_actions(Value::Null), 0),
        (with_actions(json!([])), 0),
    ] {
        restore_ok(&router, &token, &file).await;
        let stored: i64 = sqlx::query_scalar("SELECT count(*) FROM task_actions")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(stored, count);
    }
}

/// TK012-A5: hostile actions are refused with the codes of the dialog, and the data
/// stays as it was.
#[sqlx::test]
async fn hostile_actions_are_refused(pool: PgPool) {
    let (router, token) = owner(&pool).await;
    let good = action("keep", json!(1));
    restore_ok(&router, &token, &with_actions(json!([good]))).await;
    let before = exported(&router, &token).await;
    let changed = |key: &str, value: Value| {
        let mut bad = action("x", json!(1));
        set(&mut bad, key, value);
        json!([good, bad])
    };
    for (actions, want) in [
        (json!(vec![good.clone(); 11]), "action_limit"),
        (changed("type", json!("notify")), "action_invalid"),
        (changed("type", Value::Null), "action_invalid"),
        (changed("trigger", json!("timer_ended")), "action_invalid"),
        (changed("trigger", Value::Null), "action_invalid"),
        (json!([{}]), "action_invalid"),
        (changed("days", json!(-1)), "action_days"),
        (changed("days", json!(366)), "action_days"),
        (changed("days", json!(i64::MAX)), "action_days"),
        (changed("text", Value::Null), "title_empty"),
        (changed("text", json!("#only")), "title_empty"),
        (changed("text", json!("x".repeat(201))), "title_long"),
        (changed("text", json!("a\nb")), "title_chars"),
        (changed("text", json!("x #a/b/c/d")), "tag_depth"),
    ] {
        let file = with_actions(actions);
        assert_eq!(outcome(&router, &token, &file).await, want, "{file}");
    }
    // Values of another type make the file unreadable.
    for actions in [
        changed("days", json!("1")),
        changed("days", json!(1.5)),
        json!("x"),
        json!({}),
    ] {
        let code = outcome(&router, &token, &with_actions(actions)).await;
        assert!(code.starts_with("backup_"), "{code}");
    }
    assert_eq!(exported(&router, &token).await, before);
}
