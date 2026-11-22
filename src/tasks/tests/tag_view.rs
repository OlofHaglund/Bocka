//! Database tests for tag views (TA002), against `list::list` with `View::Tag`.
//! HTTP-level checks (redirects, headers, rendering) are in `http/tags.rs`. Dates
//! are relative to D = 2026-11-08 (zone `UTC`, `now` = [`NOW`]).

use sqlx::PgPool;

use super::{
    NOW, UNKNOWN, add, complete_at, insert_tag, link, sorted_titles, tag_handle, titles_in_order,
};
use crate::tasks::{
    api::TaskList, edit::update_title, list::list, tag_store::add_task_tag, views::View,
};

/// Lists `view` at [`NOW`] in zone `UTC`.
async fn at_now(pool: &PgPool, view: View) -> TaskList {
    list(pool, view, "UTC", Some(NOW)).await.unwrap()
}

/// Adds a task with the given tags (display names) through `add_task_tag`.
async fn tagged(
    pool: &PgPool,
    title: &str,
    due: Option<&str>,
    start: Option<&str>,
    tags: &[&str],
) -> (i64, String) {
    let (id, h) = add(pool, title, due, start).await;
    for tag in tags {
        add_task_tag(pool, &h, tag, Some(NOW)).await.unwrap();
    }
    (id, h)
}

/// TA002: a tag view returns the active tasks that have the tag, with any dates
/// (past, today, future, none, a future start date), newest first; tasks without
/// the tag are not returned.
#[sqlx::test]
async fn tag_view_shows_all_active_tasks_of_the_tag(pool: PgPool) {
    for (title, due, start, tags, age) in [
        ("past", Some("2026-11-01"), None, vec!["Work"], 50),
        ("today", Some("2026-11-08"), None, vec!["Work"], 40),
        ("future", Some("2026-12-24"), None, vec!["Work", "home"], 30),
        ("undated", None, None, vec!["Work"], 20),
        (
            "future start",
            Some("2026-12-31"),
            Some("2026-12-01"),
            vec!["Work"],
            10,
        ),
        ("other tag", Some("2026-11-08"), None, vec!["home"], 5),
        ("no tag", Some("2026-11-08"), None, vec![], 4),
    ] {
        let (id, _) = tagged(&pool, title, due, start, &tags).await;
        sqlx::query("UPDATE tasks SET created_at = now() - $2 * interval '1 minute' WHERE id = $1")
            .bind(id)
            .bind(age)
            .execute(&pool)
            .await
            .unwrap();
    }
    let work = tag_handle(&pool, "Work").await;
    let l = at_now(&pool, View::Tag(work.clone())).await;
    assert_eq!(
        titles_in_order(&l.active),
        ["future start", "undated", "future", "today", "past"]
    );
    assert_eq!(l.view, format!("tag:{work}"));
    assert_eq!(l.today, "2026-11-08");
    // Each row lists its tags, sorted ignoring case.
    let future = l.active.iter().find(|t| t.title == "future").unwrap();
    let names: Vec<&str> = future.tags.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["home", "Work"]);
    // The create form is prefilled with the tag (views.md).
    assert_eq!(l.prefill.tags.len(), 1);
    assert_eq!(l.prefill.tags[0].id, work);
    assert_eq!(l.prefill.tags[0].name, "Work");
    assert_eq!((l.prefill.due_date, l.prefill.start_date), (None, None));
}

/// TA002: a completed task with the tag completed today is in `completed`; one
/// completed yesterday is in neither list; a task completed today without the tag
/// is not shown; a completed task is not in `active`.
#[sqlx::test]
async fn tag_view_completed_area(pool: PgPool) {
    tagged(&pool, "active", None, None, &["Work"]).await;
    let (done_today, _) = tagged(&pool, "done today", None, None, &["Work"]).await;
    complete_at(&pool, done_today, "2026-11-08 08:00+00").await;
    let (done_old, _) = tagged(&pool, "done yesterday", None, None, &["Work"]).await;
    complete_at(&pool, done_old, "2026-11-07 12:00+00").await;
    let (untagged, _) = tagged(&pool, "done untagged", None, None, &["home"]).await;
    complete_at(&pool, untagged, "2026-11-08 09:00+00").await;
    let work = tag_handle(&pool, "Work").await;
    let l = at_now(&pool, View::Tag(work)).await;
    assert_eq!(sorted_titles(&l.active), ["active"]);
    assert_eq!(sorted_titles(&l.completed), ["done today"]);
}

/// TA002: a task tagged `#work` is in the view of the tag created as `Work`.
#[sqlx::test]
async fn tag_views_are_case_insensitive(pool: PgPool) {
    let (_, h1) = add(&pool, "one", None, None).await;
    let (_, h2) = add(&pool, "two", None, None).await;
    update_title(&pool, &h1, "one #Work", Some(NOW))
        .await
        .unwrap();
    update_title(&pool, &h2, "two #work", Some(NOW))
        .await
        .unwrap();
    let work = tag_handle(&pool, "Work").await;
    let l = at_now(&pool, View::Tag(work)).await;
    assert_eq!(sorted_titles(&l.active), ["one", "two"]);
}

/// TA002 unknown handle: `tag:<valid UUID that no tag has>` gives the same result as
/// `zzz` (Today), with no tag in the pane that does not exist and no prefill.
#[sqlx::test]
async fn unknown_tag_handle_is_today_like_zzz(pool: PgPool) {
    add(&pool, "today", Some("2026-11-08"), None).await;
    add(&pool, "undated", None, None).await;
    let unknown = at_now(&pool, View::parse(&format!("tag:{UNKNOWN}"))).await;
    let zzz = at_now(&pool, View::parse("zzz")).await;
    assert_eq!(unknown, zzz);
    assert_eq!(unknown.view, "today");
    assert_eq!(sorted_titles(&unknown.active), ["today"]);
    assert!(unknown.prefill.tags.is_empty());
    // Called with the `View::Tag` value directly (a caller that skipped parsing).
    let direct = at_now(&pool, View::Tag(UNKNOWN.to_owned())).await;
    assert_eq!(direct, zzz);
}

/// TA002 unknown handle: numbers, database ids, other cases, braces, padding, a
/// 1 MB value, SQL text, NUL, an extra `user_id` argument and a lookalike prefix
/// all behave as Today with no error.
#[sqlx::test]
async fn hostile_tag_view_values_are_today(pool: PgPool) {
    let (task, _) = add(&pool, "tagged", Some("2026-11-08"), None).await;
    let (tag_id, tag) = insert_tag(&pool, "SecretTag").await;
    link(&pool, task, tag_id).await;
    add(&pool, "today", Some("2026-11-08"), None).await;
    let today = at_now(&pool, View::Today).await;
    let huge = format!("tag:{}", "a".repeat(1 << 20));
    for raw in [
        "tag:1".to_owned(),
        format!("tag:{tag_id}"),
        format!("TAG:{tag}"),
        format!("tag:{{{tag}}}"),
        format!("tag:{tag} "),
        format!("tag:{tag}/../.."),
        format!("tag:{tag}&user_id=1"),
        format!("tag:{tag}\0"),
        "tag:<script>".to_owned(),
        "tag:'; DROP TABLE tags;--".to_owned(),
        "tag:\0".to_owned(),
        "https://evil".to_owned(),
        format!("custom:{tag}"),
        huge,
    ] {
        let l = at_now(&pool, View::parse(&raw)).await;
        // The pane is the same everywhere; compare what the view shows.
        assert_eq!(l, today, "{:?}", raw.len());
    }
    let tags_left: i64 = sqlx::query_scalar("SELECT count(*) FROM tags")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(tags_left, 1);
}

/// TA002: a tag with no active task, for example one that only has a completed
/// task: its view loads (empty, or with the task completed today) and the pane
/// list contains it, like every tag of the user.
#[sqlx::test]
async fn tag_with_no_active_task_has_a_view_and_is_in_the_pane(pool: PgPool) {
    let (today_done, _) = tagged(&pool, "done today", None, None, &["Fresh"]).await;
    complete_at(&pool, today_done, "2026-11-08 08:00+00").await;
    let (old_done, _) = tagged(&pool, "done long ago", None, None, &["Stale"]).await;
    complete_at(&pool, old_done, "2026-11-01 08:00+00").await;
    tagged(&pool, "active", None, None, &["Busy"]).await;
    let fresh = tag_handle(&pool, "Fresh").await;
    let stale = tag_handle(&pool, "Stale").await;
    let l = at_now(&pool, View::Tag(fresh.clone())).await;
    assert!(l.active.is_empty());
    assert_eq!(sorted_titles(&l.completed), ["done today"]);
    assert_eq!(l.view, format!("tag:{fresh}"));
    let l = at_now(&pool, View::Tag(stale.clone())).await;
    assert!(l.active.is_empty() && l.completed.is_empty());
    assert_eq!(
        l.view,
        format!("tag:{stale}"),
        "the view exists, it is not Today"
    );
    let names: Vec<&str> = l.tags.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["Busy", "Fresh", "Stale"]);
}

/// TA002 / views.md: the pane's tags are all tags sorted by name ignoring case,
/// with handles; they are the same in every view.
#[sqlx::test]
async fn pane_tags_are_sorted_ignoring_case(pool: PgPool) {
    tagged(&pool, "one", None, None, &["banana", "Cherry", "apple"]).await;
    for view in [View::Today, View::Tomorrow, View::All] {
        let l = at_now(&pool, view).await;
        let names: Vec<&str> = l.tags.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["apple", "banana", "Cherry"]);
        for t in &l.tags {
            assert_eq!(t.id, tag_handle(&pool, &t.name).await);
        }
    }
}

/// TA002 / TK002: the rows of any view carry their tags sorted ignoring case.
#[sqlx::test]
async fn rows_carry_their_own_tags(pool: PgPool) {
    tagged(&pool, "row", None, None, &["Zed", "alpha", "Mid"]).await;
    tagged(&pool, "other row", None, None, &["alpha"]).await;
    let l = at_now(&pool, View::All).await;
    let row = l.active.iter().find(|t| t.title == "row").unwrap();
    let names: Vec<&str> = row.tags.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["alpha", "Mid", "Zed"]);
    let other = l.active.iter().find(|t| t.title == "other row").unwrap();
    assert_eq!(other.tags.len(), 1);
    assert_eq!(other.tags[0].id, row.tags[0].id, "the same tag, one handle");
}
