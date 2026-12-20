//! The actions `change_title` and `notify` and the title that comes back in backups
//! (TK014, `design/timer.md` "Backup"): they survive a round trip and work afterwards,
//! older files restore without them, and hostile values are refused with the codes of
//! the dialog while nothing changes (TK014-A5).

use serde_json::{Value, json};
use sqlx::PgPool;

use super::*;
use crate::tasks::{
    edit::get_detail,
    service::set_completed,
    timer_store::{run_due, start},
};

/// [`small`] with its task repeating on Mondays and these fields set.
fn with(fields: &[(&str, Value)]) -> Value {
    let mut file = small();
    let task = &mut file["tasks"][0];
    set(task, "due_date", json!("2026-11-09"));
    let monday = rule("weekly", None, None, Some(1), None, None, "2026-11-09");
    set(task, "recurrence", monday);
    for (key, value) in fields {
        set(task, key, value.clone());
    }
    file
}

/// An action of a file.
fn action(trigger: &str, kind: &str, text: Value) -> Value {
    json!({ "trigger": trigger, "type": kind, "text": text, "days": null })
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

/// TK014: both types (a `notify` has no text) and the title that comes back are in the
/// file and work after the restore; a waiting notification and what undoes a check are
/// not.
#[sqlx::test]
async fn the_title_and_the_types_survive_a_round_trip(pool: PgPool) {
    let (router, token) = owner(&pool).await;
    let actions = json!([
        action("completed", "notify", Value::Null),
        action("timer_ended", "change_title", json!("<b>Hang up</b>")),
        action("timer_ended", "notify", Value::Null),
    ]);
    restore_ok(&router, &token, &with(&[("actions", actions.clone())])).await;
    let now = 1_794_139_200;
    start(&pool, &id(101), "1", Some(now)).await.unwrap();
    assert_eq!(run_due(&pool, Some(now + 60)).await.unwrap(), 1);

    let first = exported(&router, &token).await;
    let task = &first["tasks"][0];
    assert_eq!(task["actions"], actions);
    assert_eq!(
        (&task["title"], &task["title_before"]),
        (&json!("<b>Hang up</b>"), &json!("small task"))
    );
    assert!(!first.to_string().contains("Time is up"));
    restore_ok(&router, &token, &first).await;
    assert_eq!(exported(&router, &token).await, first);
    let waiting: i64 = sqlx::query_scalar("SELECT count(*) FROM action_notifications")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(waiting, 0);

    let check = |completed, shown| {
        let pool = &pool;
        async move {
            set_completed(pool, &id(101), completed, shown, "UTC", Some(now))
                .await
                .unwrap();
            get_detail(pool, &id(101)).await.unwrap().title
        }
    };
    assert_eq!(check(true, "2026-11-09").await, "small task");
    let checked = exported(&router, &token).await;
    assert!(checked["tasks"][0].get("title_before").is_none());
    assert_eq!(check(false, "").await, "<b>Hang up</b>");
}

/// TK014: a file without `title_before` (or with `null`) restores with none, and it
/// replaces the one that was there; a `notify` without `text` and `days` is fine.
#[sqlx::test]
async fn files_without_them_restore(pool: PgPool) {
    let (router, token) = owner(&pool).await;
    let long = "x".repeat(200);
    let short = json!([{ "trigger": "completed", "type": "notify" }]);
    for (file, want) in [
        (with(&[("title_before", json!("Old"))]), Some("Old")),
        (small(), None),
        (with(&[("title_before", json!(long))]), Some(long.as_str())),
        (
            with(&[("title_before", Value::Null), ("actions", short)]),
            None,
        ),
    ] {
        restore_ok(&router, &token, &file).await;
        let stored: Option<String> = sqlx::query_scalar("SELECT original FROM task_titles")
            .fetch_optional(&pool)
            .await
            .unwrap();
        assert_eq!(stored.as_deref(), want);
    }
}

/// TK014-A5: hostile values are refused and the data stays as it was.
#[sqlx::test]
async fn hostile_values_are_refused(pool: PgPool) {
    let (router, token) = owner(&pool).await;
    restore_ok(&router, &token, &with(&[("title_before", json!("Old"))])).await;
    let before = exported(&router, &token).await;
    let title = |value: Value| with(&[("title_before", value)]);
    let one = |kind: &str, text: Value, days: Value| {
        let mut bad = action("timer_ended", kind, text);
        set(&mut bad, "days", days);
        let good = action("completed", "notify", Value::Null);
        with(&[("actions", json!([good, bad]))])
    };
    let none = Value::Null;
    for (file, want) in [
        (title(json!("")), "title_empty"),
        (title(json!(" ")), "title_empty"),
        (title(json!("x".repeat(201))), "title_long"),
        (title(json!("a\nb")), "title_chars"),
        (title(json!("a\u{202e}b")), "title_chars"),
        (one("notify", json!("x"), none.clone()), "action_invalid"),
        (one("notify", none.clone(), json!(1)), "action_invalid"),
        (one("change_title", json!("x"), json!(0)), "action_invalid"),
        (
            one("change_title", json!("x #tag"), none.clone()),
            "action_tag",
        ),
        (
            one("change_title", none.clone(), none.clone()),
            "title_empty",
        ),
        (
            one("change_title", json!("x".repeat(201)), none.clone()),
            "title_long",
        ),
        (
            one("change_title", json!("a\tb"), none.clone()),
            "title_chars",
        ),
        (one("email", json!("x"), none.clone()), "action_invalid"),
    ] {
        assert_eq!(outcome(&router, &token, &file).await, want, "{file}");
    }
    for value in [json!(1), json!(["x"]), json!(true)] {
        let code = outcome(&router, &token, &title(value)).await;
        assert!(code.starts_with("backup_"), "{code}");
    }
    assert_eq!(exported(&router, &token).await, before);
}
