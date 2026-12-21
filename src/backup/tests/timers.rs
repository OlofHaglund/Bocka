//! Task timers in backups (TK013, `design/timer.md` "Backup"): the length and the
//! `timer_ended` actions survive a round trip, a running timer does not, and hostile
//! values are refused while nothing changes (TK013-A3).

use serde_json::{Value, json};
use sqlx::PgPool;

use super::*;
use crate::tasks::timer_store::{run_due, start, status};

/// [`small`] with the field `key` on its task.
fn with(key: &str, value: Value) -> Value {
    let mut file = small();
    set(&mut file["tasks"][0], key, value);
    file
}

/// `n` actions for `trigger`, titled `<trigger> 0` and so on.
fn actions(trigger: &str, n: usize) -> Vec<Value> {
    (0..n)
        .map(|i| {
            json!({ "trigger": trigger, "type": "create_task",
                    "text": format!("{trigger} {i}"), "days": i })
        })
        .collect()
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

/// TK013: the length and 10 actions for each trigger come back, also from a file that
/// mixes them. Whether the timer runs is not in the file: after a restore it is stopped.
#[sqlx::test]
async fn timers_survive_a_round_trip_stopped(pool: PgPool) {
    let (router, token) = owner(&pool).await;
    let (checked, ended) = (actions("completed", 10), actions("timer_ended", 10));
    let mixed: Vec<Value> = ended
        .iter()
        .zip(&checked)
        .flat_map(|(a, b)| [a.clone(), b.clone()])
        .collect();
    let mut file = with("actions", json!(mixed));
    set(&mut file["tasks"][0], "timer_minutes", json!(1440));
    restore_ok(&router, &token, &file).await;
    let first = exported(&router, &token).await;
    assert_eq!(first["tasks"][0]["timer_minutes"], 1440);
    assert_eq!(
        first["tasks"][0]["actions"],
        json!([checked, ended].concat())
    );

    let now = 1_794_139_200;
    start(&pool, &id(101), "1440", Some(now)).await.unwrap();
    assert_eq!(exported(&router, &token).await, first, "running");
    restore_ok(&router, &token, &first).await;
    assert_eq!(exported(&router, &token).await, first);
    assert_eq!(run_due(&pool, Some(now + 90_000)).await.unwrap(), 0);
    let shown = status(&pool, Some(now + 90_000)).await.unwrap();
    assert!(shown.running.is_empty() && shown.ended.is_empty());

    // It works after the restore: the timer's ten actions, not the others.
    start(&pool, &id(101), "1", Some(now)).await.unwrap();
    assert_eq!(run_due(&pool, Some(now + 60)).await.unwrap(), 1);
    let after = exported(&router, &token).await;
    let made = &after["tasks"].as_array().unwrap()[1..];
    assert_eq!(made.len(), 10);
    for task in made {
        assert!(task["title"].as_str().unwrap().starts_with("timer_ended"));
        assert!(task.get("timer_minutes").is_none(), "left out when none");
    }
}

/// TK013: a file without a length (or with `null`) restores without a timer.
#[sqlx::test]
async fn files_without_a_length_restore(pool: PgPool) {
    let (router, token) = owner(&pool).await;
    for (file, want) in [
        (with("timer_minutes", json!(1)), Some(1)),
        (small(), None),
        (with("timer_minutes", json!(5)), Some(5)),
        (with("timer_minutes", Value::Null), None),
    ] {
        restore_ok(&router, &token, &file).await;
        let stored: Option<i32> = sqlx::query_scalar("SELECT minutes FROM task_timers")
            .fetch_optional(&pool)
            .await
            .unwrap();
        assert_eq!(stored, want);
    }
}

/// TK013-A3: hostile lengths and an 11th action for the timer are refused with the codes
/// of the dialog, and the data stays as it was.
#[sqlx::test]
async fn hostile_timers_are_refused(pool: PgPool) {
    let (router, token) = owner(&pool).await;
    restore_ok(&router, &token, &with("timer_minutes", json!(5))).await;
    let before = exported(&router, &token).await;
    for minutes in [0, -1, 1441, i64::MIN, i64::MAX] {
        let file = with("timer_minutes", json!(minutes));
        let got = outcome(&router, &token, &file).await;
        assert_eq!(got, "timer_invalid", "{minutes}");
    }
    for minutes in [json!("5"), json!(1.5), json!([5]), json!(true), json!(1e30)] {
        let file = with("timer_minutes", minutes);
        let got = outcome(&router, &token, &file).await;
        assert!(got.starts_with("backup_"), "{got}");
    }
    let eleven = [actions("completed", 1), actions("timer_ended", 11)].concat();
    let got = outcome(&router, &token, &with("actions", json!(eleven))).await;
    assert_eq!(got, "action_limit");
    let mut bad = actions("timer_ended", 2);
    set(&mut bad[1], "days", json!(366));
    let got = outcome(&router, &token, &with("actions", json!(bad))).await;
    assert_eq!(got, "action_days");
    assert_eq!(exported(&router, &token).await, before);
}
