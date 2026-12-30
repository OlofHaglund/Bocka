//! Tests for editing tasks (TK004) and descriptions (TK005).
//! HTTP-level checks (session, Origin, status codes, rendering) are in
//! `http/edit.rs`. Expected values come from the user stories and
//! `design/task-model.md`, not from the code.

use super::{
    NOW, UNKNOWN, add,
    app::{get_detail, list, set_completed, update_dates, update_description, update_title},
    at, bounded, complete_at, create, names_on, snapshot,
};
use super::{count, tag_count};
use crate::auth::tests::data::day;
use crate::tasks::book::records::Task;
use crate::{
    storage::file::Storage,
    tasks::{error::TaskError, views::View},
};

/// Runs every edit function with `handle` and returns the code of each result
/// (`"ok"` for success): detail, title, description, dates.
async fn every_function(storage: &Storage, handle: &str) -> Vec<String> {
    fn code<T>(r: Result<T, TaskError>) -> String {
        r.map_or_else(|e| e.code().to_owned(), |_| "ok".to_owned())
    }
    vec![
        code(get_detail(storage, handle).await),
        code(update_title(storage, handle, "edited", None).await),
        code(update_description(storage, handle, "edited").await),
        code(update_dates(storage, handle, "2026-11-20", "", &Default::default(), "").await),
    ]
}

/// TK004: updating the title, then the dates, changes only those fields;
/// `completed_at`, `created_at`, `public_id`, the owner and the description do
/// not change.
#[tokio::test]
async fn title_then_dates_change_only_their_fields() {
    let storage = Storage::in_memory();
    let h = add(
        &storage,
        "old title",
        Some("2026-11-20"),
        Some("2026-11-10"),
    )
    .await;
    update_description(&storage, &h, "some details")
        .await
        .unwrap();
    let before = snapshot(&storage, &h).await;

    let detail = update_title(&storage, &h, "  New title  ", None)
        .await
        .unwrap();
    assert_eq!(detail.title, "New title");
    assert_eq!(detail.id, h);
    let after_title = snapshot(&storage, &h).await;
    assert_eq!(
        after_title,
        Task {
            title: "New title".into(),
            ..before.clone()
        }
    );

    let detail = update_dates(
        &storage,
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
    let after_dates = snapshot(&storage, &h).await;
    assert_eq!(
        after_dates,
        Task {
            title: "New title".into(),
            due: Some(day("2026-12-01")),
            start: Some(day("2026-11-15")),
            ..before
        }
    );
    // The read model shows the same values.
    let read = get_detail(&storage, &h).await.unwrap();
    assert_eq!(read, detail);
}

/// TK004 unknown handle, TK005: every function with a valid UUID that no task has
/// is `task_gone`, returns nothing, creates no tag, and the text equals that for a
/// malformed handle (the response cannot tell the cases apart).
#[tokio::test]
async fn unknown_handle_is_task_gone_like_a_malformed_one() {
    let storage = Storage::in_memory();
    let h = add(&storage, "secret", Some("2026-11-20"), None).await;
    update_description(&storage, &h, "private text")
        .await
        .unwrap();
    let before = snapshot(&storage, &h).await;
    assert_eq!(every_function(&storage, UNKNOWN).await, ["task_gone"; 4]);
    assert_eq!(every_function(&storage, "x").await, ["task_gone"; 4]);
    let unknown = get_detail(&storage, UNKNOWN).await.unwrap_err();
    let malformed = get_detail(&storage, "x").await.unwrap_err();
    assert_eq!(unknown.to_string(), malformed.to_string());
    assert_eq!(format!("{unknown:?}"), format!("{malformed:?}"));
    // A title with a tag token must not create a tag for an unknown task.
    let err = update_title(&storage, UNKNOWN, "x #leak", None)
        .await
        .unwrap_err();
    assert_eq!(err.code(), "task_gone");
    let tags = tag_count(&storage).await;
    assert_eq!(tags, 0);
    assert_eq!(snapshot(&storage, &h).await, before);
    // The real task still reads its own data.
    let own = get_detail(&storage, &h).await.unwrap();
    assert_eq!(own.description.as_deref(), Some("private text"));
}

/// TK004-A1, TK005-A1, TK004-A8: small numbers are not handles.
#[tokio::test]
async fn small_numbers_are_not_handles() {
    let storage = Storage::in_memory();
    let h = add(&storage, "mine", None, None).await;
    let before = snapshot(&storage, &h).await;
    for raw in ["1", "2", "-1"] {
        assert_eq!(
            every_function(&storage, raw).await,
            ["task_gone"; 4],
            "{raw}"
        );
    }
    assert_eq!(snapshot(&storage, &h).await, before);
}

/// TK004-A8, TK005-A1: malformed handles are `task_gone` on every function, with
/// no 500 and no write, and `tasks` still exists; the uppercase form of an own
/// handle is accepted.
#[tokio::test]
async fn malformed_handles_are_task_gone_and_uppercase_is_accepted() {
    let storage = Storage::in_memory();
    let h = add(&storage, "mine", None, None).await;
    let before = snapshot(&storage, &h).await;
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
            every_function(&storage, &raw).await,
            ["task_gone"; 4],
            "{:?}",
            raw.len()
        );
    }
    assert_eq!(snapshot(&storage, &h).await, before);
    let count = count(&storage).await;
    assert_eq!(count, 1);
    assert_eq!(every_function(&storage, &h.to_uppercase()).await, ["ok"; 4]);
}

/// TK004-A5: invalid titles give their code and leave the stored title (and the
/// whole row) unchanged; 200 characters and surrounding whitespace are accepted.
#[tokio::test]
async fn title_rules_hold_when_editing() {
    let storage = Storage::in_memory();
    let h = add(&storage, "original", None, None).await;
    let before = snapshot(&storage, &h).await;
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
        let err = update_title(&storage, &h, raw, None).await.unwrap_err();
        assert_eq!(err.code(), code, "{raw:?}");
    }
    assert_eq!(snapshot(&storage, &h).await, before);
    let exact = "y".repeat(200);
    let detail = update_title(&storage, &h, &exact, None).await.unwrap();
    assert_eq!(detail.title, exact);
    let detail = update_title(&storage, &h, " \u{3000}padded\u{3000} \n", None)
        .await
        .unwrap();
    assert_eq!(detail.title, "padded");
    let multibyte = "\u{1F642}".repeat(200);
    let detail = update_title(&storage, &h, &multibyte, None).await.unwrap();
    assert_eq!(detail.title.chars().count(), 200);
}

/// TK004-A5: hostile dates each give their code and change nothing; a start after
/// the due date is `date_order` whatever the stored values are.
#[tokio::test]
async fn hostile_dates_are_rejected_and_change_nothing() {
    let storage = Storage::in_memory();
    let h = add(&storage, "t", Some("2026-11-20"), Some("2026-11-10")).await;
    let before = snapshot(&storage, &h).await;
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
        let err = update_dates(&storage, &h, due, start, &Default::default(), "")
            .await
            .unwrap_err();
        assert_eq!(err.code(), code, "{due:?} {start:?}");
    }
    assert_eq!(snapshot(&storage, &h).await, before);
}

/// TK004: a due date earlier than the stored start date is `date_order` when the
/// start is sent as the same value, and accepted when an empty start is sent;
/// clearing both clears both; same-day dates and surrounding ASCII whitespace
/// are accepted.
#[tokio::test]
async fn dates_are_saved_together_from_the_request_values() {
    let storage = Storage::in_memory();
    let h = add(&storage, "t", Some("2026-11-20"), Some("2026-11-10")).await;
    let err = update_dates(
        &storage,
        &h,
        "2026-11-05",
        "2026-11-10",
        &Default::default(),
        "",
    )
    .await
    .unwrap_err();
    assert_eq!(err.code(), "date_order");
    let detail = update_dates(&storage, &h, "2026-11-05", "", &Default::default(), "")
        .await
        .unwrap();
    assert_eq!(detail.due_date.as_deref(), Some("2026-11-05"));
    assert_eq!(detail.start_date, None);
    let detail = update_dates(&storage, &h, "", "", &Default::default(), "")
        .await
        .unwrap();
    assert_eq!((detail.due_date, detail.start_date), (None, None));
    let row = snapshot(&storage, &h).await;
    assert_eq!((row.due, row.start), (None, None));
    // A start with no due date, the same day for both, and padded text.
    let detail = update_dates(&storage, &h, "", "2026-11-09", &Default::default(), "")
        .await
        .unwrap();
    assert_eq!(detail.start_date.as_deref(), Some("2026-11-09"));
    let detail = update_dates(
        &storage,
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
        &storage,
        &h,
        "2000-01-01",
        "2000-01-01",
        &Default::default(),
        "",
    )
    .await
    .unwrap();
    assert_eq!(detail.due_date.as_deref(), Some("2000-01-01"));
    let detail = update_dates(&storage, &h, "2100-12-31", "", &Default::default(), "")
        .await
        .unwrap();
    assert_eq!(detail.due_date.as_deref(), Some("2100-12-31"));
}

/// TK004-A6: a completed task can be edited and `completed_at` is
/// unchanged; a task completed yesterday does not move into today's completed
/// area by an edit; an uncompleted task stays active.
#[tokio::test]
async fn editing_never_changes_completion() {
    let storage = Storage::in_memory();
    let h = add(&storage, "done", Some("2026-11-08"), None).await;
    complete_at(&storage, &h, "2026-11-07 12:00+00").await;
    let before = snapshot(&storage, &h).await;
    update_title(&storage, &h, "renamed #tagged", None)
        .await
        .unwrap();
    update_description(&storage, &h, "notes").await.unwrap();
    update_dates(
        &storage,
        &h,
        "2026-11-08",
        "2026-11-01",
        &Default::default(),
        "",
    )
    .await
    .unwrap();
    let after = snapshot(&storage, &h).await;
    assert_eq!(after.completed_at, before.completed_at);
    assert_eq!(after.created_at, before.created_at);
    assert_eq!(after.title, "renamed");
    let detail = get_detail(&storage, &h).await.unwrap();
    assert!(detail.completed);
    let l = list(&storage, View::All, "UTC", Some(NOW)).await.unwrap();
    assert!(l.completed.is_empty() && l.active.is_empty());
    // A task completed today stays in today's area, with the edited title.
    let h2 = add(&storage, "today done", None, None).await;
    complete_at(&storage, &h2, "2026-11-08 08:00+00").await;
    update_title(&storage, &h2, "today renamed", None)
        .await
        .unwrap();
    let l = list(&storage, View::All, "UTC", Some(NOW)).await.unwrap();
    assert_eq!(super::sorted_titles(&l.completed), ["today renamed"]);
    // An active task stays active.
    let h3 = add(&storage, "active", None, None).await;
    update_title(&storage, &h3, "still active", None)
        .await
        .unwrap();
    assert_eq!(snapshot(&storage, &h3).await.completed_at, None);
}

/// TK004-A6: an edit during 20 concurrent check/uncheck calls ends consistent:
/// title and dates are the last written values and `completed_at` is either null
/// or not null, with no error.
#[tokio::test]
async fn edits_during_concurrent_checks_end_consistent() {
    let storage = Storage::in_memory();
    let h = add(&storage, "start", None, None).await;
    bounded(async {
        let mut joins = Vec::new();
        for i in 0..20 {
            let (p, h) = (storage.clone(), h.clone());
            joins.push(tokio::spawn(async move {
                set_completed(&p, &h, i % 2 == 0, "", "UTC", None)
                    .await
                    .unwrap();
            }));
        }
        let (p, h2) = (storage.clone(), h.clone());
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
    let row = snapshot(&storage, &h).await;
    assert_eq!(row.title, "title 9");
    assert_eq!(row.due, Some(day("2026-11-19")));
    assert_eq!(row.start, Some(day("2026-11-01")));
    let detail = get_detail(&storage, &h).await.unwrap();
    assert_eq!(detail.completed, row.completed_at.is_some());
}

/// TK004-A6: 20 concurrent title saves with different titles leave exactly one of
/// them, never a mix; a later sequential save wins.
#[tokio::test]
async fn concurrent_title_saves_leave_exactly_one() {
    let storage = Storage::in_memory();
    let h = add(&storage, "start", None, None).await;
    let titles: Vec<String> = (0..20)
        .map(|i| format!("title-{i}-{}", "x".repeat(150)))
        .collect();
    bounded(async {
        let mut joins = Vec::new();
        for t in &titles {
            let (p, h, t) = (storage.clone(), h.clone(), t.clone());
            joins.push(tokio::spawn(async move {
                update_title(&p, &h, &t, None).await.unwrap();
            }));
        }
        for j in joins {
            j.await.unwrap();
        }
    })
    .await;
    let stored = snapshot(&storage, &h).await.title;
    assert!(titles.contains(&stored), "{stored}");
    update_title(&storage, &h, "the last one", None)
        .await
        .unwrap();
    assert_eq!(snapshot(&storage, &h).await.title, "the last one");
}

/// TK004 (title with `#word`): the tag is added to the task and the title is
/// stored without it; existing tags are kept.
#[tokio::test]
async fn saving_a_title_with_a_tag_adds_the_tag_and_cleans_the_title() {
    let storage = Storage::in_memory();
    let h = add(&storage, "plain", None, None).await;
    let detail = update_title(&storage, &h, "Buy milk #Shop #home", None)
        .await
        .unwrap();
    assert_eq!(detail.title, "Buy milk");
    let names: Vec<&str> = detail.tags.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["home", "Shop"]);
    assert_eq!(snapshot(&storage, &h).await.title, "Buy milk");
    // A second save keeps the first tags and adds the new one.
    update_title(&storage, &h, "Buy milk #shop #extra", None)
        .await
        .unwrap();
    assert_eq!(names_on(&storage, &h).await, ["Shop", "extra", "home"]);
}

// ------------------------------------------------------------- description

/// TK005: saving, reading back and clearing a description; the title, dates,
/// tags and `completed_at` do not change; the saved value is normalised.
#[tokio::test]
async fn description_is_saved_read_back_and_cleared() {
    let storage = Storage::in_memory();
    let h = add(&storage, "t", Some("2026-11-20"), Some("2026-11-10")).await;
    complete_at(&storage, &h, "2026-11-08 08:00+00").await;
    update_title(&storage, &h, "t #keep", None).await.unwrap();
    let before = snapshot(&storage, &h).await;
    let detail = update_description(&storage, &h, "\r\n  line 1\r\n\tline 2\rline 3  \n")
        .await
        .unwrap();
    assert_eq!(
        detail.description.as_deref(),
        Some("line 1\n\tline 2\nline 3")
    );
    let read = get_detail(&storage, &h).await.unwrap();
    assert_eq!(read.description, detail.description);
    assert_eq!(read.title, "t");
    assert_eq!(names_on(&storage, &h).await, ["keep"]);
    let after = snapshot(&storage, &h).await;
    assert_eq!(
        after,
        Task {
            description: Some("line 1\n\tline 2\nline 3".into()),
            ..before.clone()
        }
    );
    // Empty or whitespace-only clears it (stored as none), not an error.
    for empty in ["", "  \n\t "] {
        update_description(&storage, &h, "set again").await.unwrap();
        let detail = update_description(&storage, &h, empty).await.unwrap();
        assert_eq!(detail.description, None);
        let stored = snapshot(&storage, &h).await.description;
        assert_eq!(stored, None);
    }
}

/// TK005-A5: invalid descriptions are rejected with their code and write
/// nothing; the limits are exactly 2000 characters, counted as characters.
#[tokio::test]
async fn description_rules_hold() {
    let storage = Storage::in_memory();
    let h = add(&storage, "t", None, None).await;
    update_description(&storage, &h, "keep me").await.unwrap();
    let before = snapshot(&storage, &h).await;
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
        let err = update_description(&storage, &h, raw).await.unwrap_err();
        assert_eq!(err.code(), code, "{:?}", raw.len());
    }
    assert_eq!(snapshot(&storage, &h).await, before);
    let exact = "y".repeat(2000);
    let detail = update_description(&storage, &h, &exact).await.unwrap();
    assert_eq!(detail.description.as_deref(), Some(exact.as_str()));
    let emoji = "\u{1F642}".repeat(2000);
    let detail = update_description(&storage, &h, &emoji).await.unwrap();
    assert_eq!(detail.description.unwrap().chars().count(), 2000);
}

/// TK005-A7: 20 concurrent description saves with different texts leave exactly
/// one of them.
#[tokio::test]
async fn concurrent_description_saves_leave_exactly_one() {
    let storage = Storage::in_memory();
    let h = add(&storage, "t", None, None).await;
    let texts: Vec<String> = (0..20)
        .map(|i| format!("text {i}\n{}", "z".repeat(1500)))
        .collect();
    bounded(async {
        let mut joins = Vec::new();
        for t in &texts {
            let (p, h, t) = (storage.clone(), h.clone(), t.clone());
            joins.push(tokio::spawn(async move {
                update_description(&p, &h, &t).await.unwrap();
            }));
        }
        for j in joins {
            j.await.unwrap();
        }
    })
    .await;
    let stored = snapshot(&storage, &h).await.description.unwrap();
    assert!(texts.contains(&stored));
}

/// TK005 / TK002: the list payload has no description, and its size does not
/// depend on the description length.
#[tokio::test]
async fn list_does_not_carry_descriptions() {
    let storage = Storage::in_memory();
    let h = add(&storage, "row", None, None).await;
    let short = format!(
        "{:?}",
        list(&storage, View::All, "UTC", Some(NOW)).await.unwrap()
    );
    update_description(&storage, &h, &"SECRET-DESCRIPTION ".repeat(100))
        .await
        .unwrap();
    let long = format!(
        "{:?}",
        list(&storage, View::All, "UTC", Some(NOW)).await.unwrap()
    );
    assert_eq!(short, long);
    assert!(!long.contains("SECRET-DESCRIPTION"));
    assert!(!long.to_lowercase().contains("description"));
}

/// Sanity: `create` still works with the time argument used by these tests.
#[tokio::test]
async fn created_task_is_editable_at_a_fixed_time() {
    let storage = Storage::in_memory();
    let id = create(&storage, "made", "", "", Some(NOW)).await.unwrap();
    let h = id;
    update_title(
        &storage,
        &h,
        "made, then edited",
        Some(at("2026-11-08 12:00+00")),
    )
    .await
    .unwrap();
    assert_eq!(snapshot(&storage, &h).await.title, "made, then edited");
}
