//! Database tests for editing tasks (TK004) and descriptions (TK005), against
//! `edit::get_detail`, `update_title`, `update_description` and `update_dates`.
//! HTTP-level checks (session, Origin, status codes, rendering) are in
//! `http/edit.rs`. Expected values come from the user stories and
//! `design/task-model.md`, not from the code.

use sqlx::PgPool;

use super::{NOW, UNKNOWN, add, at, bounded, complete_at, create, handle_of, names_on, snapshot};
use crate::tasks::{
    edit::{get_detail, update_dates, update_description, update_title},
    error::TaskError,
    list::list,
    service::set_completed,
    views::View,
};

/// Runs every edit function with `handle` and returns the code of each result
/// (`"ok"` for success): detail, title, description, dates.
async fn every_function(pool: &PgPool, handle: &str) -> Vec<String> {
    fn code<T>(r: Result<T, TaskError>) -> String {
        r.map_or_else(|e| e.code().to_owned(), |_| "ok".to_owned())
    }
    vec![
        code(get_detail(pool, handle).await),
        code(update_title(pool, handle, "edited", None).await),
        code(update_description(pool, handle, "edited").await),
        code(update_dates(pool, handle, "2026-11-20", "", &Default::default(), "").await),
    ]
}

/// TK004: updating the title, then the dates, changes only those fields;
/// `completed_at`, `created_at`, `public_id`, the owner and the description do
/// not change; `updated_at` moves.
#[sqlx::test]
async fn title_then_dates_change_only_their_fields(pool: PgPool) {
    let (id, h) = add(&pool, "old title", Some("2026-11-20"), Some("2026-11-10")).await;
    update_description(&pool, &h, "some details").await.unwrap();
    let before = snapshot(&pool, &h).await;

    let detail = update_title(&pool, &h, "  New title  ", None)
        .await
        .unwrap();
    assert_eq!(detail.title, "New title");
    assert_eq!(detail.id, h);
    let after_title = snapshot(&pool, &h).await;
    assert!(after_title.updated > before.updated);
    assert_eq!(
        after_title,
        super::Row {
            title: "New title".into(),
            updated: after_title.updated,
            ..before.clone()
        }
    );

    let detail = update_dates(
        &pool,
        &h,
        "2026-12-01",
        "2026-11-15",
        &Default::default(),
        "",
    )
    .await
    .unwrap();
    assert_eq!(detail.due_date.as_deref(), Some("2026-12-01"));
    assert_eq!(detail.start_date.as_deref(), Some("2026-11-15"));
    let after_dates = snapshot(&pool, &h).await;
    assert!(after_dates.updated > after_title.updated);
    assert_eq!(
        after_dates,
        super::Row {
            title: "New title".into(),
            due: Some("2026-12-01".into()),
            start: Some("2026-11-15".into()),
            updated: after_dates.updated,
            ..before
        }
    );
    // The read model shows the same values.
    let read = get_detail(&pool, &h).await.unwrap();
    assert_eq!(read, detail);
    assert_eq!(handle_of(&pool, id).await, h);
}

/// TK004 unknown handle, TK005: every function with a valid UUID that no task has
/// is `task_gone`, returns nothing, creates no tag, and the text equals that for a
/// malformed handle (the response cannot tell the cases apart).
#[sqlx::test]
async fn unknown_handle_is_task_gone_like_a_malformed_one(pool: PgPool) {
    let (_, h) = add(&pool, "secret", Some("2026-11-20"), None).await;
    update_description(&pool, &h, "private text").await.unwrap();
    let before = snapshot(&pool, &h).await;
    assert_eq!(every_function(&pool, UNKNOWN).await, ["task_gone"; 4]);
    assert_eq!(every_function(&pool, "x").await, ["task_gone"; 4]);
    let unknown = get_detail(&pool, UNKNOWN).await.unwrap_err();
    let malformed = get_detail(&pool, "x").await.unwrap_err();
    assert_eq!(unknown.to_string(), malformed.to_string());
    assert_eq!(format!("{unknown:?}"), format!("{malformed:?}"));
    // A title with a tag token must not create a tag for an unknown task.
    let err = update_title(&pool, UNKNOWN, "x #leak", None)
        .await
        .unwrap_err();
    assert_eq!(err.code(), "task_gone");
    let tags: i64 = sqlx::query_scalar("SELECT count(*) FROM tags")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(tags, 0);
    assert_eq!(snapshot(&pool, &h).await, before);
    // The real task still reads its own data.
    let own = get_detail(&pool, &h).await.unwrap();
    assert_eq!(own.description.as_deref(), Some("private text"));
}

/// TK004-A1, TK005-A1, TK004-A8: `task=1` and `task=<db id>` are not handles.
#[sqlx::test]
async fn database_ids_are_not_handles(pool: PgPool) {
    let (id, h) = add(&pool, "mine", None, None).await;
    let before = snapshot(&pool, &h).await;
    for raw in ["1", "2", id.to_string().as_str()] {
        assert_eq!(every_function(&pool, raw).await, ["task_gone"; 4], "{raw}");
    }
    assert_eq!(snapshot(&pool, &h).await, before);
}

/// TK004-A8, TK005-A1: malformed handles are `task_gone` on every function, with
/// no 500 and no write, and `tasks` still exists; the uppercase form of an own
/// handle is accepted.
#[sqlx::test]
async fn malformed_handles_are_task_gone_and_uppercase_is_accepted(pool: PgPool) {
    let (_, h) = add(&pool, "mine", None, None).await;
    let before = snapshot(&pool, &h).await;
    for raw in [
        String::new(),
        "x".to_owned(),
        "a".repeat(1 << 20),
        "'; DROP TABLE tasks;--".to_owned(),
        format!("{{{h}}}"),
        format!("{h}\0"),
        format!(" {h}"),
        h.replace('-', ""),
    ] {
        assert_eq!(
            every_function(&pool, &raw).await,
            ["task_gone"; 4],
            "{:?}",
            raw.len()
        );
    }
    assert_eq!(snapshot(&pool, &h).await, before);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM tasks")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 1);
    assert_eq!(every_function(&pool, &h.to_uppercase()).await, ["ok"; 4]);
}

/// TK004-A5: invalid titles give their code and leave the stored title (and the
/// whole row) unchanged; 200 characters and surrounding whitespace are accepted.
#[sqlx::test]
async fn title_rules_hold_when_editing(pool: PgPool) {
    let (_, h) = add(&pool, "original", None, None).await;
    let before = snapshot(&pool, &h).await;
    let long = "x".repeat(201);
    for (raw, code) in [
        ("", "title_empty"),
        ("   ", "title_empty"),
        ("\t \n", "title_empty"),
        (long.as_str(), "title_long"),
        ("a\nb", "title_chars"),
        ("a\0b", "title_chars"),
        ("a\u{202E}b", "title_chars"),
        ("a\u{200B}b", "title_chars"),
        ("a\tb", "title_chars"),
        ("#only #tags", "title_empty"),
    ] {
        let err = update_title(&pool, &h, raw, None).await.unwrap_err();
        assert_eq!(err.code(), code, "{raw:?}");
    }
    assert_eq!(snapshot(&pool, &h).await, before);
    let exact = "y".repeat(200);
    let detail = update_title(&pool, &h, &exact, None).await.unwrap();
    assert_eq!(detail.title, exact);
    let detail = update_title(&pool, &h, " \u{3000}padded\u{3000} \n", None)
        .await
        .unwrap();
    assert_eq!(detail.title, "padded");
    let multibyte = "\u{1F642}".repeat(200);
    let detail = update_title(&pool, &h, &multibyte, None).await.unwrap();
    assert_eq!(detail.title.chars().count(), 200);
}

/// TK004-A5: hostile dates each give their code and change nothing; a start after
/// the due date is `date_order` whatever the stored values are.
#[sqlx::test]
async fn hostile_dates_are_rejected_and_change_nothing(pool: PgPool) {
    let (_, h) = add(&pool, "t", Some("2026-11-20"), Some("2026-11-10")).await;
    let before = snapshot(&pool, &h).await;
    for (due, start, code) in [
        ("2026-02-30", "", "date_invalid"),
        ("", "2026-02-30", "date_invalid"),
        ("1999-12-31", "", "date_range"),
        ("", "1999-12-31", "date_range"),
        ("2101-01-01", "", "date_range"),
        ("", "2101-01-01", "date_range"),
        (
            "\u{FF12}\u{FF10}\u{FF12}\u{FF16}-\u{FF11}\u{FF11}-\u{FF10}\u{FF18}",
            "",
            "date_invalid",
        ),
        (
            "\u{0968}\u{0966}\u{0968}\u{096C}-\u{0967}\u{0967}-\u{0966}\u{096E}",
            "",
            "date_invalid",
        ),
        (
            "",
            "\u{0968}\u{0966}\u{0968}\u{096C}-\u{0967}\u{0967}-\u{0966}\u{096E}",
            "date_invalid",
        ),
        ("2026-1-5", "", "date_invalid"),
        ("2026/11/08", "", "date_invalid"),
        ("not a date", "", "date_invalid"),
        ("2026-11-08'; --", "", "date_invalid"),
        ("2026-11-05", "2026-11-10", "date_order"),
        // Each date alone is valid against the stored other one (start 11-10, due
        // 11-20) but the pair is not.
        ("2026-11-12", "2026-11-15", "date_order"),
    ] {
        let err = update_dates(&pool, &h, due, start, &Default::default(), "")
            .await
            .unwrap_err();
        assert_eq!(err.code(), code, "{due:?} {start:?}");
    }
    assert_eq!(snapshot(&pool, &h).await, before);
}

/// TK004: a due date earlier than the stored start date is `date_order` when the
/// start is sent as the same value, and accepted when an empty start is sent;
/// clearing both clears both; same-day dates and surrounding ASCII whitespace
/// are accepted.
#[sqlx::test]
async fn dates_are_saved_together_from_the_request_values(pool: PgPool) {
    let (_, h) = add(&pool, "t", Some("2026-11-20"), Some("2026-11-10")).await;
    let err = update_dates(
        &pool,
        &h,
        "2026-11-05",
        "2026-11-10",
        &Default::default(),
        "",
    )
    .await
    .unwrap_err();
    assert_eq!(err.code(), "date_order");
    let detail = update_dates(&pool, &h, "2026-11-05", "", &Default::default(), "")
        .await
        .unwrap();
    assert_eq!(detail.due_date.as_deref(), Some("2026-11-05"));
    assert_eq!(detail.start_date, None);
    let detail = update_dates(&pool, &h, "", "", &Default::default(), "")
        .await
        .unwrap();
    assert_eq!((detail.due_date, detail.start_date), (None, None));
    let row = snapshot(&pool, &h).await;
    assert_eq!((row.due, row.start), (None, None));
    // A start with no due date, the same day for both, and padded text.
    let detail = update_dates(&pool, &h, "", "2026-11-09", &Default::default(), "")
        .await
        .unwrap();
    assert_eq!(detail.start_date.as_deref(), Some("2026-11-09"));
    let detail = update_dates(
        &pool,
        &h,
        " 2026-11-09 ",
        "2026-11-09",
        &Default::default(),
        "",
    )
    .await
    .unwrap();
    assert_eq!(detail.due_date.as_deref(), Some("2026-11-09"));
    let detail = update_dates(
        &pool,
        &h,
        "2000-01-01",
        "2000-01-01",
        &Default::default(),
        "",
    )
    .await
    .unwrap();
    assert_eq!(detail.due_date.as_deref(), Some("2000-01-01"));
    let detail = update_dates(&pool, &h, "2100-12-31", "", &Default::default(), "")
        .await
        .unwrap();
    assert_eq!(detail.due_date.as_deref(), Some("2100-12-31"));
}

/// TK004-A6, AS-25: a completed task can be edited and `completed_at` is
/// unchanged; a task completed yesterday does not move into today's completed
/// area by an edit; an uncompleted task stays active.
#[sqlx::test]
async fn editing_never_changes_completion(pool: PgPool) {
    let (id, h) = add(&pool, "done", Some("2026-11-08"), None).await;
    complete_at(&pool, id, "2026-11-07 12:00+00").await;
    let before = snapshot(&pool, &h).await;
    update_title(&pool, &h, "renamed #tagged", None)
        .await
        .unwrap();
    update_description(&pool, &h, "notes").await.unwrap();
    update_dates(
        &pool,
        &h,
        "2026-11-08",
        "2026-11-01",
        &Default::default(),
        "",
    )
    .await
    .unwrap();
    let after = snapshot(&pool, &h).await;
    assert_eq!(after.completed, before.completed);
    assert_eq!(after.created, before.created);
    assert_eq!(after.title, "renamed");
    let detail = get_detail(&pool, &h).await.unwrap();
    assert!(detail.completed);
    let l = list(&pool, View::All, "UTC", Some(NOW)).await.unwrap();
    assert!(l.completed.is_empty() && l.active.is_empty());
    // A task completed today stays in today's area, with the edited title.
    let (id2, h2) = add(&pool, "today done", None, None).await;
    complete_at(&pool, id2, "2026-11-08 08:00+00").await;
    update_title(&pool, &h2, "today renamed", None)
        .await
        .unwrap();
    let l = list(&pool, View::All, "UTC", Some(NOW)).await.unwrap();
    assert_eq!(super::sorted_titles(&l.completed), ["today renamed"]);
    // An active task stays active.
    let (_, h3) = add(&pool, "active", None, None).await;
    update_title(&pool, &h3, "still active", None)
        .await
        .unwrap();
    assert_eq!(snapshot(&pool, &h3).await.completed, None);
}

/// TK004-A6: an edit during 20 concurrent check/uncheck calls ends consistent:
/// title and dates are the last written values and `completed_at` is either null
/// or not null, with no error.
#[sqlx::test]
async fn edits_during_concurrent_checks_end_consistent(pool: PgPool) {
    let (_, h) = add(&pool, "start", None, None).await;
    bounded(async {
        let mut joins = Vec::new();
        for i in 0..20 {
            let (p, h) = (pool.clone(), h.clone());
            joins.push(tokio::spawn(async move {
                set_completed(&p, &h, i % 2 == 0, "", "UTC", None)
                    .await
                    .unwrap();
            }));
        }
        let (p, h2) = (pool.clone(), h.clone());
        joins.push(tokio::spawn(async move {
            for i in 0..10 {
                update_title(&p, &h2, &format!("title {i}"), None)
                    .await
                    .unwrap();
                update_dates(
                    &p,
                    &h2,
                    &format!("2026-11-{:02}", 10 + i),
                    "2026-11-01",
                    &Default::default(),
                    "",
                )
                .await
                .unwrap();
            }
        }));
        for j in joins {
            j.await.unwrap();
        }
    })
    .await;
    let row = snapshot(&pool, &h).await;
    assert_eq!(row.title, "title 9");
    assert_eq!(row.due.as_deref(), Some("2026-11-19"));
    assert_eq!(row.start.as_deref(), Some("2026-11-01"));
    let detail = get_detail(&pool, &h).await.unwrap();
    assert_eq!(detail.completed, row.completed.is_some());
}

/// TK004-A6: 20 concurrent title saves with different titles leave exactly one of
/// them, never a mix; a later sequential save wins.
#[sqlx::test]
async fn concurrent_title_saves_leave_exactly_one(pool: PgPool) {
    let (_, h) = add(&pool, "start", None, None).await;
    let titles: Vec<String> = (0..20)
        .map(|i| format!("title-{i}-{}", "x".repeat(150)))
        .collect();
    bounded(async {
        let mut joins = Vec::new();
        for t in &titles {
            let (p, h, t) = (pool.clone(), h.clone(), t.clone());
            joins.push(tokio::spawn(async move {
                update_title(&p, &h, &t, None).await.unwrap();
            }));
        }
        for j in joins {
            j.await.unwrap();
        }
    })
    .await;
    let stored = snapshot(&pool, &h).await.title;
    assert!(titles.contains(&stored), "{stored}");
    update_title(&pool, &h, "the last one", None).await.unwrap();
    assert_eq!(snapshot(&pool, &h).await.title, "the last one");
}

/// TK004 (title with `#word`): the tag is added to the task and the title is
/// stored without it; existing tags are kept.
#[sqlx::test]
async fn saving_a_title_with_a_tag_adds_the_tag_and_cleans_the_title(pool: PgPool) {
    let (_, h) = add(&pool, "plain", None, None).await;
    let detail = update_title(&pool, &h, "Buy milk #Shop #home", None)
        .await
        .unwrap();
    assert_eq!(detail.title, "Buy milk");
    let names: Vec<&str> = detail.tags.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["home", "Shop"]);
    assert_eq!(snapshot(&pool, &h).await.title, "Buy milk");
    // A second save keeps the first tags and adds the new one.
    update_title(&pool, &h, "Buy milk #shop #extra", None)
        .await
        .unwrap();
    assert_eq!(names_on(&pool, &h).await, ["Shop", "extra", "home"]);
}

// ------------------------------------------------------------- description

/// TK005: saving, reading back and clearing a description; the title, dates,
/// tags and `completed_at` do not change; the saved value is normalised.
#[sqlx::test]
async fn description_is_saved_read_back_and_cleared(pool: PgPool) {
    let (id, h) = add(&pool, "t", Some("2026-11-20"), Some("2026-11-10")).await;
    complete_at(&pool, id, "2026-11-08 08:00+00").await;
    update_title(&pool, &h, "t #keep", None).await.unwrap();
    let before = snapshot(&pool, &h).await;
    let detail = update_description(&pool, &h, "\r\n  line 1\r\n\tline 2\rline 3  \n")
        .await
        .unwrap();
    assert_eq!(
        detail.description.as_deref(),
        Some("line 1\n\tline 2\nline 3")
    );
    let read = get_detail(&pool, &h).await.unwrap();
    assert_eq!(read.description, detail.description);
    assert_eq!(read.title, "t");
    assert_eq!(names_on(&pool, &h).await, ["keep"]);
    let after = snapshot(&pool, &h).await;
    assert!(after.updated > before.updated);
    assert_eq!(
        after,
        super::Row {
            description: Some("line 1\n\tline 2\nline 3".into()),
            updated: after.updated,
            ..before.clone()
        }
    );
    // Empty or whitespace-only clears it (stored NULL), not an error.
    for empty in ["", "  \n\t "] {
        update_description(&pool, &h, "set again").await.unwrap();
        let detail = update_description(&pool, &h, empty).await.unwrap();
        assert_eq!(detail.description, None);
        let stored: Option<String> =
            sqlx::query_scalar("SELECT description FROM tasks WHERE public_id = $1::uuid")
                .bind(&h)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(stored, None);
    }
}

/// TK005-A5: invalid descriptions are rejected with their code and write
/// nothing; the limits are exactly 2000 characters, counted as characters.
#[sqlx::test]
async fn description_rules_hold(pool: PgPool) {
    let (_, h) = add(&pool, "t", None, None).await;
    update_description(&pool, &h, "keep me").await.unwrap();
    let before = snapshot(&pool, &h).await;
    let too_long = "x".repeat(2001);
    let megabyte = "x".repeat(1 << 20);
    for (raw, code) in [
        (too_long.as_str(), "description_long"),
        (megabyte.as_str(), "description_long"),
        ("a\0b", "description_chars"),
        ("a\u{0007}b", "description_chars"),
        ("a\u{007F}b", "description_chars"),
        ("a\u{202E}b", "description_chars"),
        ("a\u{200B}b", "description_chars"),
    ] {
        let err = update_description(&pool, &h, raw).await.unwrap_err();
        assert_eq!(err.code(), code, "{:?}", raw.len());
    }
    assert_eq!(snapshot(&pool, &h).await, before);
    let exact = "y".repeat(2000);
    let detail = update_description(&pool, &h, &exact).await.unwrap();
    assert_eq!(detail.description.as_deref(), Some(exact.as_str()));
    let emoji = "\u{1F642}".repeat(2000);
    let detail = update_description(&pool, &h, &emoji).await.unwrap();
    assert_eq!(detail.description.unwrap().chars().count(), 2000);
}

/// TK005-A5: the database `CHECK` rejects a direct insert or update of a
/// description of 2001 characters, and accepts 2000.
#[sqlx::test]
async fn database_check_limits_the_description_length(pool: PgPool) {
    let insert = |n: usize| {
        let pool = pool.clone();
        async move {
            sqlx::query("INSERT INTO tasks (title, description) VALUES ('t', $1)")
                .bind("x".repeat(n))
                .execute(&pool)
                .await
        }
    };
    assert!(insert(2001).await.is_err());
    assert!(insert(2000).await.is_ok());
    let (_, h) = add(&pool, "t", None, None).await;
    let update = sqlx::query("UPDATE tasks SET description = $2 WHERE public_id = $1::uuid")
        .bind(&h)
        .bind("x".repeat(2001))
        .execute(&pool)
        .await;
    assert!(update.is_err());
}

/// TK005-A7: 20 concurrent description saves with different texts leave exactly
/// one of them.
#[sqlx::test]
async fn concurrent_description_saves_leave_exactly_one(pool: PgPool) {
    let (_, h) = add(&pool, "t", None, None).await;
    let texts: Vec<String> = (0..20)
        .map(|i| format!("text {i}\n{}", "z".repeat(1500)))
        .collect();
    bounded(async {
        let mut joins = Vec::new();
        for t in &texts {
            let (p, h, t) = (pool.clone(), h.clone(), t.clone());
            joins.push(tokio::spawn(async move {
                update_description(&p, &h, &t).await.unwrap();
            }));
        }
        for j in joins {
            j.await.unwrap();
        }
    })
    .await;
    let stored = snapshot(&pool, &h).await.description.unwrap();
    assert!(texts.contains(&stored));
}

/// TK005 / TK002: the list payload has no description, and its size does not
/// depend on the description length.
#[sqlx::test]
async fn list_does_not_carry_descriptions(pool: PgPool) {
    let (_, h) = add(&pool, "row", None, None).await;
    let short = format!(
        "{:?}",
        list(&pool, View::All, "UTC", Some(NOW)).await.unwrap()
    );
    update_description(&pool, &h, &"SECRET-DESCRIPTION ".repeat(100))
        .await
        .unwrap();
    let long = format!(
        "{:?}",
        list(&pool, View::All, "UTC", Some(NOW)).await.unwrap()
    );
    assert_eq!(short, long);
    assert!(!long.contains("SECRET-DESCRIPTION"));
    assert!(!long.to_lowercase().contains("description"));
}

/// Sanity: `create` still works with the time argument used by these tests.
#[sqlx::test]
async fn created_task_is_editable_at_a_fixed_time(pool: PgPool) {
    let id = create(&pool, "made", "", "", Some(NOW)).await.unwrap();
    let h = handle_of(&pool, id).await;
    update_title(
        &pool,
        &h,
        "made, then edited",
        Some(at(&pool, "2026-11-08 12:00+00").await),
    )
    .await
    .unwrap();
    assert_eq!(snapshot(&pool, &h).await.title, "made, then edited");
}
