//! Database tests for old completed tasks (TK016, `design/task-model.md` "Old completed
//! tasks"): `completed::list`, `completed::set_keep` and `completed::remove_old`, all
//! with an injected `now`. Expected values are the validation checks and abuse cases of
//! `user-stories/TK016-Old-Completed-Tasks.md`. The server functions, the page,
//! unchecking and deleting from the list are in `http/completed.rs`, restores in
//! `backup/tests/completed.rs`.
//!
//! A fresh test database holds the removal back until 24 hours after its migration
//! (`cleanup_after`), so most tests first clear it with [`ready`].

use sqlx::PgPool;

use super::{NOW, at, count, create_tagged, handle_of, tag_names};
use crate::tasks::{
    completed::{list, remove_old, set_keep},
    delete::{delete_task, undo_delete_task},
    error::TaskError,
};

/// One day in seconds.
const DAY: i64 = 86_400;

/// Lets the removal run at once, as on an instance installed long ago.
async fn ready(pool: &PgPool) {
    sqlx::query("UPDATE instance SET cleanup_after = NULL")
        .execute(pool)
        .await
        .unwrap();
}

/// Inserts a task checked at `completed` (SQL timestamp; `None`: open), created a day
/// before, with the parent `parent`; returns its id.
async fn put(pool: &PgPool, title: &str, completed: Option<&str>, parent: Option<i64>) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO tasks (title, created_at, completed_at, parent_id)
         VALUES ($1, COALESCE($2::timestamptz, '2020-01-01') - interval '1 day',
                 $2::timestamptz, $3)
         RETURNING id",
    )
    .bind(title)
    .bind(completed)
    .bind(parent)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// The titles of all stored tasks, sorted.
async fn stored(pool: &PgPool) -> Vec<String> {
    sqlx::query_scalar("SELECT title FROM tasks ORDER BY title")
        .fetch_all(pool)
        .await
        .unwrap()
}

/// The titles of the completed stored tasks, sorted.
async fn stored_completed(pool: &PgPool) -> Vec<String> {
    sqlx::query_scalar("SELECT title FROM tasks WHERE completed_at IS NOT NULL ORDER BY title")
        .fetch_all(pool)
        .await
        .unwrap()
}

/// The titles of the list at `now` in UTC, in its order.
async fn listed(pool: &PgPool, now: i64) -> Vec<String> {
    let found = list(pool, "UTC", Some(now)).await.unwrap();
    found.tasks.into_iter().map(|t| t.title).collect()
}

/// The setting and the hold-back instant (Unix seconds, rounded up).
async fn instance(pool: &PgPool) -> (String, Option<i64>) {
    sqlx::query_as(
        "SELECT keep_completed, ceil(extract(epoch FROM cleanup_after))::bigint
           FROM instance WHERE id = 1",
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

/// The error code of a result, `"ok"` for success.
fn code<T>(r: &Result<T, TaskError>) -> String {
    r.as_ref()
        .map_or_else(|e| e.code().to_owned(), |_| "ok".to_owned())
}

/// A1: one second inside the month stays and is listed; exactly a month and one second
/// past it are removed and were not listed. The list shows exactly the completed tasks
/// that stay; open tasks stay and are never listed; a second run removes nothing.
#[sqlx::test]
async fn one_second_on_each_side_of_the_month(pool: PgPool) {
    ready(&pool).await;
    assert_eq!(at(&pool, "2026-10-08 12:00:00+00").await, NOW - 31 * DAY);
    put(&pool, "inside", Some("2026-10-08 12:00:01+00"), None).await;
    put(&pool, "half", Some("2026-10-08 12:00:00.5+00"), None).await;
    put(&pool, "edge", Some("2026-10-08 12:00:00+00"), None).await;
    put(&pool, "outside", Some("2026-10-08 11:59:59+00"), None).await;
    put(&pool, "ancient", Some("2001-01-01 00:00+00"), None).await;
    put(&pool, "open", None, None).await;
    assert_eq!(listed(&pool, NOW).await, ["inside", "half"]);
    assert_eq!(remove_old(&pool, Some(NOW)).await.unwrap(), 3);
    assert_eq!(stored(&pool).await, ["half", "inside", "open"]);
    let mut shown = listed(&pool, NOW).await;
    shown.sort();
    assert_eq!(shown, stored_completed(&pool).await);
    assert_eq!(remove_old(&pool, Some(NOW)).await.unwrap(), 0);
    // A second later both have passed the month.
    assert!(listed(&pool, NOW + 1).await.is_empty());
    assert_eq!(remove_old(&pool, Some(NOW + 1)).await.unwrap(), 2);
    assert_eq!(stored(&pool).await, ["open"]);
}

/// A1: a month is the calendar month: from the 31st it reaches back to the last day of
/// February (28th, 29th in a leap year) and of November, not 30 or 31 days.
#[sqlx::test]
async fn the_month_is_a_calendar_month(pool: PgPool) {
    ready(&pool).await;
    for (now, back) in [
        ("2027-03-31 12:00+00", "2027-02-28 12:00"),
        ("2028-03-31 12:00+00", "2028-02-29 12:00"),
        ("2026-12-31 12:00+00", "2026-11-30 12:00"),
        ("2027-03-01 12:00+00", "2027-02-01 12:00"),
    ] {
        sqlx::query("DELETE FROM tasks")
            .execute(&pool)
            .await
            .unwrap();
        let now = at(&pool, now).await;
        put(&pool, "in", Some(&format!("{back}:01+00")), None).await;
        put(&pool, "out", Some(&format!("{back}:00+00")), None).await;
        assert_eq!(listed(&pool, now).await, ["in"], "{back}");
        assert_eq!(remove_old(&pool, Some(now)).await.unwrap(), 1, "{back}");
        assert_eq!(stored(&pool).await, ["in"], "{back}");
    }
}

/// A new instance keeps one month; the list is newest first with the day in the owner's
/// zone and today, subtasks with their parent's title and tags; open tasks are absent.
#[sqlx::test]
async fn the_list_is_newest_first_with_the_day_of_the_zone(pool: PgPool) {
    assert_eq!(instance(&pool).await.0, "month");
    let parent = put(&pool, "parent", None, None).await;
    put(&pool, "early", Some("2026-11-08 05:00+00"), None).await;
    put(&pool, "late", Some("2026-11-08 11:00+00"), Some(parent)).await;
    put(&pool, "mid", Some("2026-11-08 08:00+00"), None).await;
    create_tagged(&pool, "tagged #home/kitchen", "", Some(NOW - 600))
        .await
        .unwrap();
    sqlx::query("UPDATE tasks SET completed_at = '2026-11-01 10:00+00' WHERE title = 'tagged'")
        .execute(&pool)
        .await
        .unwrap();
    let west = list(&pool, "Pacific/Pago_Pago", Some(NOW)).await.unwrap();
    assert_eq!(west.keep, "month");
    assert!(!west.more);
    assert_eq!(west.today, "2026-11-08");
    let summary: Vec<(&str, &str, Option<&str>)> = west
        .tasks
        .iter()
        .map(|t| {
            (
                t.title.as_str(),
                t.completed_on.as_str(),
                t.parent.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            ("late", "2026-11-08", Some("parent")),
            ("mid", "2026-11-07", None),
            ("early", "2026-11-07", None),
            ("tagged", "2026-10-31", None),
        ]
    );
    let names: Vec<&str> = west.tasks[3].tags.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["home/kitchen"]);
    let east = list(&pool, "Pacific/Kiritimati", Some(NOW)).await.unwrap();
    assert_eq!(east.today, "2026-11-09");
    let days: Vec<&str> = east.tasks.iter().map(|t| t.completed_on.as_str()).collect();
    assert_eq!(
        days,
        ["2026-11-09", "2026-11-08", "2026-11-08", "2026-11-02"]
    );
}

/// A4: the list has at most 500 rows, the newest, and says when there are more; tasks
/// past the month do not count toward "more".
#[sqlx::test]
async fn the_list_stops_at_500_and_says_so(pool: PgPool) {
    let fill = |n: i64| {
        let pool = pool.clone();
        async move {
            sqlx::query(
                "INSERT INTO tasks (title, created_at, completed_at)
                 SELECT 'done ' || g, '2026-01-01', to_timestamp($1::bigint) - g * interval '1 minute'
                   FROM generate_series(1, $2::bigint) AS g",
            )
            .bind(NOW)
            .bind(n)
            .execute(&pool)
            .await
            .unwrap();
        }
    };
    fill(500).await;
    put(&pool, "old", Some("2026-09-01 00:00+00"), None).await;
    let full = list(&pool, "UTC", Some(NOW)).await.unwrap();
    assert_eq!((full.tasks.len(), full.more), (500, false));
    assert_eq!(full.tasks[0].title, "done 1");
    assert_eq!(full.tasks[499].title, "done 500");
    put(&pool, "newest", Some("2026-11-08 11:59:59+00"), None).await;
    let over = list(&pool, "UTC", Some(NOW)).await.unwrap();
    assert_eq!((over.tasks.len(), over.more), (500, true));
    assert_eq!(over.tasks[0].title, "newest");
    assert_eq!(over.tasks[499].title, "done 499");
    // With "never" the old one counts too.
    set_keep(&pool, "never", Some(NOW)).await.unwrap();
    sqlx::query("DELETE FROM tasks WHERE title = 'newest'")
        .execute(&pool)
        .await
        .unwrap();
    let all = list(&pool, "UTC", Some(NOW)).await.unwrap();
    assert_eq!(
        (all.tasks.len(), all.more, all.keep.as_str()),
        (500, true, "never")
    );
}

/// A1: with "Never" nothing is removed, however old, and the list shows all completed
/// tasks; back to "One month" they wait 24 hours.
#[sqlx::test]
async fn never_removes_nothing_and_lists_everything(pool: PgPool) {
    ready(&pool).await;
    put(&pool, "ancient", Some("2001-01-01 00:00+00"), None).await;
    put(&pool, "recent", Some("2026-11-07 00:00+00"), None).await;
    put(&pool, "open", None, None).await;
    set_keep(&pool, "never", Some(NOW)).await.unwrap();
    for later in [NOW, NOW + DAY, NOW + 3650 * DAY] {
        assert_eq!(remove_old(&pool, Some(later)).await.unwrap(), 0);
    }
    assert_eq!(listed(&pool, NOW + 3650 * DAY).await, ["recent", "ancient"]);
    assert_eq!(stored(&pool).await.len(), 3);
}

/// A1: an upgraded (here: freshly migrated) instance waits 24 hours after the migration
/// before the first removal: not a second earlier.
#[sqlx::test]
async fn the_first_removal_waits_24_hours_after_the_migration(pool: PgPool) {
    let (keep, after) = instance(&pool).await;
    assert_eq!(keep, "month");
    let after = after.expect("cleanup_after is set by the migration");
    let now: i64 = sqlx::query_scalar("SELECT ceil(extract(epoch FROM now()))::bigint")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(
        (now + DAY - 3600..=now + DAY).contains(&after),
        "{after} vs {now}"
    );
    put(&pool, "ancient", Some("2001-01-01 00:00+00"), None).await;
    assert_eq!(remove_old(&pool, Some(after - 1)).await.unwrap(), 0);
    // The list already hides it: it shows what stays after the wait.
    assert!(listed(&pool, after - 1).await.is_empty());
    assert_eq!(remove_old(&pool, None).await.unwrap(), 0, "the real clock");
    assert_eq!(remove_old(&pool, Some(after)).await.unwrap(), 1);
}

/// A1: switching from "Never" to "One month" waits 24 hours; choosing "One month" again
/// does not move the wait; choosing it when it already was needs no wait.
#[sqlx::test]
async fn switching_back_to_a_month_waits_24_hours(pool: PgPool) {
    ready(&pool).await;
    put(&pool, "a", Some("2020-01-01 00:00+00"), None).await;
    set_keep(&pool, "month", Some(NOW)).await.unwrap();
    assert_eq!(instance(&pool).await, ("month".into(), None));
    set_keep(&pool, "never", Some(NOW)).await.unwrap();
    assert_eq!(instance(&pool).await, ("never".into(), None));
    set_keep(&pool, "month", Some(NOW)).await.unwrap();
    assert_eq!(instance(&pool).await, ("month".into(), Some(NOW + DAY)));
    set_keep(&pool, "month", Some(NOW + 3600)).await.unwrap();
    assert_eq!(instance(&pool).await.1, Some(NOW + DAY), "not moved");
    assert_eq!(remove_old(&pool, Some(NOW + DAY - 1)).await.unwrap(), 0);
    assert_eq!(remove_old(&pool, Some(NOW + DAY)).await.unwrap(), 1);
    // Never, then later One month again: a new wait from then.
    put(&pool, "b", Some("2020-01-01 00:00+00"), None).await;
    set_keep(&pool, "never", Some(NOW + 2 * DAY)).await.unwrap();
    set_keep(&pool, "month", Some(NOW + 2 * DAY)).await.unwrap();
    assert_eq!(remove_old(&pool, Some(NOW + 3 * DAY - 1)).await.unwrap(), 0);
    assert_eq!(remove_old(&pool, Some(NOW + 3 * DAY)).await.unwrap(), 1);
}

/// A1: anything but `month` and `never` is `keep_invalid` and changes nothing; the
/// database refuses other values too.
#[sqlx::test]
async fn only_month_and_never_are_accepted(pool: PgPool) {
    set_keep(&pool, "never", Some(NOW)).await.unwrap();
    let before = instance(&pool).await;
    for bad in [
        "",
        "Month",
        "MONTH",
        " month",
        "never ",
        "week",
        "1 month",
        "0",
        "forever",
        "month'--",
        "month\u{0}",
        "månad",
    ] {
        assert_eq!(
            code(&set_keep(&pool, bad, Some(NOW)).await),
            "keep_invalid",
            "{bad:?}"
        );
    }
    assert_eq!(instance(&pool).await, before);
    for bad in ["week", "", "Month"] {
        let r = sqlx::query("UPDATE instance SET keep_completed = $1")
            .bind(bad)
            .execute(&pool)
            .await;
        let e = r.expect_err(bad);
        assert!(
            e.to_string().contains("instance_keep_completed"),
            "{bad}: {e}"
        );
    }
    let r = sqlx::query("UPDATE instance SET keep_completed = NULL")
        .execute(&pool)
        .await;
    assert!(r.is_err());
}

/// A1: a parent stays while a subtask is open or was checked within the month; it goes
/// with its subtasks when all are old; a completed subtask of an open parent stays.
#[sqlx::test]
async fn subtasks_keep_their_parent(pool: PgPool) {
    ready(&pool).await;
    let old = Some("2026-09-01 00:00+00");
    let p1 = put(&pool, "p1 open sub", old, None).await;
    put(&pool, "s1 open", None, Some(p1)).await;
    let p2 = put(&pool, "p2 recent sub", old, None).await;
    put(&pool, "s2 recent", Some("2026-10-08 12:00:01+00"), Some(p2)).await;
    put(&pool, "s2 old", old, Some(p2)).await;
    let p3 = put(&pool, "p3 all old", old, None).await;
    put(&pool, "s3 old", old, Some(p3)).await;
    put(&pool, "s3 older", Some("2020-01-01 00:00+00"), Some(p3)).await;
    let p4 = put(&pool, "p4 open", None, None).await;
    put(&pool, "s4 old", old, Some(p4)).await;
    // A recent parent with an old subtask stays.
    let p5 = put(&pool, "p5 recent", Some("2026-11-01 00:00+00"), None).await;
    put(&pool, "s5 old", old, Some(p5)).await;
    assert_eq!(listed(&pool, NOW).await, ["p5 recent", "s2 recent"]);
    assert_eq!(remove_old(&pool, Some(NOW)).await.unwrap(), 3);
    assert_eq!(
        stored(&pool).await,
        [
            "p1 open sub",
            "p2 recent sub",
            "p4 open",
            "p5 recent",
            "s1 open",
            "s2 old",
            "s2 recent",
            "s4 old",
            "s5 old"
        ]
    );
    // When "s2 recent" has passed the month, p2 goes with both subtasks.
    assert_eq!(remove_old(&pool, Some(NOW + 1)).await.unwrap(), 3);
    assert!(
        !stored(&pool)
            .await
            .iter()
            .any(|t| t.starts_with("p2") || t.starts_with("s2"))
    );
}

/// A1: a completed task with an active repeat rule stays; one whose rule has ended goes
/// with the rule.
#[sqlx::test]
async fn active_repeat_rules_keep_the_task(pool: PgPool) {
    ready(&pool).await;
    let old = Some("2020-01-01 00:00+00");
    let active = put(&pool, "active rule", old, None).await;
    let ended = put(&pool, "ended rule", old, None).await;
    for (id, on) in [(active, true), (ended, false)] {
        sqlx::query(
            "INSERT INTO task_recurrence (task_id, kind, weekday, anchor, active)
             VALUES ($1, 'weekly', '1', '2019-12-30', $2)",
        )
        .bind(id)
        .bind(on)
        .execute(&pool)
        .await
        .unwrap();
    }
    assert_eq!(remove_old(&pool, Some(NOW)).await.unwrap(), 1);
    assert_eq!(stored(&pool).await, ["active rule"]);
    let rules: i64 = sqlx::query_scalar("SELECT count(*) FROM task_recurrence")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(rules, 1);
}

/// A removed task's tags are cleaned up up to the main tag; tags that an open task, a
/// view, an event or an event template uses stay, and so do their parents.
#[sqlx::test]
async fn tags_are_cleaned_up_unless_used(pool: PgPool) {
    ready(&pool).await;
    for (i, title) in [
        "gone #a/b/c",
        "kept by view #v/x",
        "kept by event #e",
        "kept by template #tpl/y",
        "kept by task #shared",
    ]
    .iter()
    .enumerate()
    {
        create_tagged(&pool, title, "", Some(NOW - 3600 + i as i64))
            .await
            .unwrap();
    }
    create_tagged(&pool, "open #shared", "", Some(NOW - 3000))
        .await
        .unwrap();
    sqlx::query("UPDATE tasks SET completed_at = '2020-01-01' WHERE title <> 'open'")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "WITH v AS (INSERT INTO views (name, name_key, match_mode) VALUES ('V', 'v', 'any')
                    RETURNING id),
              e AS (INSERT INTO events (name, name_key, start_date, end_date)
                    VALUES ('E', 'e', '2026-12-01', '2026-12-02') RETURNING id),
              t AS (INSERT INTO event_templates (name, name_key, length_days)
                    VALUES ('T', 't', 1) RETURNING id),
              a AS (INSERT INTO view_tags SELECT v.id, g.id FROM v, tags g WHERE g.name = 'v'),
              b AS (INSERT INTO event_tags SELECT e.id, g.id FROM e, tags g WHERE g.name = 'e')
         INSERT INTO event_template_tags SELECT t.id, g.id FROM t, tags g WHERE g.name = 'tpl'",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(remove_old(&pool, Some(NOW)).await.unwrap(), 5);
    assert_eq!(stored(&pool).await, ["open"]);
    assert_eq!(tag_names(&pool).await, ["e", "shared", "tpl", "v"]);
}

/// A4: more than one batch of 200 is removed in one call, subtasks included; open tasks
/// stay; the removal frees room under the limit of 2000 tasks.
#[sqlx::test]
async fn many_tasks_go_in_batches_and_free_room(pool: PgPool) {
    ready(&pool).await;
    sqlx::raw_sql(
        "INSERT INTO tasks (title, created_at, completed_at)
         SELECT 'old ' || g, '2020-01-01', '2020-02-01'::timestamptz + g * interval '1 minute'
           FROM generate_series(1, 1250) AS g;
         INSERT INTO tasks (title, created_at, completed_at, parent_id)
         SELECT 'sub ' || id, '2020-01-01', '2020-03-01', id FROM tasks
          WHERE title IN ('old 1', 'old 200', 'old 201', 'old 1250');
         INSERT INTO tasks (title, created_at)
         SELECT 'open ' || g, '2020-01-01' FROM generate_series(1, 500) AS g;
         INSERT INTO tasks (title, created_at, completed_at)
         SELECT 'recent ' || g, '2020-01-01', '2026-11-01' FROM generate_series(1, 246) AS g",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(count(&pool).await, 2000);
    let full = create_tagged(&pool, "one more", "", Some(NOW)).await;
    assert_eq!(code(&full), "task_total");
    assert_eq!(remove_old(&pool, Some(NOW)).await.unwrap(), 1254);
    assert_eq!(count(&pool).await, 746);
    let left: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM tasks WHERE title LIKE 'old %' OR title LIKE 'sub %'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(left, 0);
    // There is room again (the 500 open tasks fill the open limit, so a checked
    // one is made room for first).
    sqlx::query("UPDATE tasks SET completed_at = '2026-11-01' WHERE title = 'open 1'")
        .execute(&pool)
        .await
        .unwrap();
    let id = create_tagged(&pool, "one more", "", Some(NOW))
        .await
        .unwrap();
    assert!(id > 0);
}

/// References from other tables (event and template pauses, actions, created tasks,
/// timers, titles, notifications, phases, undo snapshots) neither block the removal nor
/// break what refers to the removed task; the open tasks they point at stay.
#[sqlx::test]
async fn references_neither_block_nor_break_the_removal(pool: PgPool) {
    ready(&pool).await;
    let old = Some("2020-01-01 00:00+00");
    let t = put(&pool, "old", old, None).await;
    let made = put(&pool, "made by old", None, None).await;
    let other = put(&pool, "renamed", None, None).await;
    let sub = put(&pool, "deleted sub", None, Some(t)).await;
    let sub_handle = handle_of(&pool, sub).await;
    sqlx::query(
        "INSERT INTO task_recurrence (task_id, kind, weekday, anchor, active)
         VALUES ($1, 'weekly', '1', '2019-12-30', false)",
    )
    .bind(t)
    .execute(&pool)
    .await
    .unwrap();
    let sql = format!(
        "INSERT INTO events (name, name_key, start_date, end_date)
         VALUES ('E', 'e', '2026-12-01', '2026-12-02');
         INSERT INTO event_pauses SELECT id, {t} FROM events;
         INSERT INTO event_task_phases (event_id, task_id, phase)
         SELECT id, {t}, 'after' FROM events;
         INSERT INTO event_templates (name, name_key, length_days) VALUES ('T', 't', 1);
         INSERT INTO event_template_pauses SELECT id, {t} FROM event_templates;
         INSERT INTO task_actions (task_id, trigger, position, kind, text)
         VALUES ({t}, 'completed', 0, 'create_task', 'made by old');
         INSERT INTO action_created_tasks VALUES ({made}, {t}, '{{}}');
         INSERT INTO task_timers (task_id, minutes, ended_at) VALUES ({t}, 5, '2020-01-01');
         INSERT INTO task_titles (task_id, original, checked_with) VALUES ({t}, 'x', {t});
         INSERT INTO task_titles (task_id, original, checked_with) VALUES ({other}, 'y', {t});
         INSERT INTO action_notifications VALUES ({t}, 'old', 'body', '2020-01-01');"
    );
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
        .execute(&pool)
        .await
        .unwrap();
    // The open subtask is deleted alone: now nothing holds its parent back.
    let token = delete_task(&pool, &sub_handle).await.unwrap();
    assert_eq!(remove_old(&pool, Some(NOW)).await.unwrap(), 1);
    assert_eq!(stored(&pool).await, ["made by old", "renamed"]);
    let rows: (i64, i64, i64, i64, i64, i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM event_pauses), (SELECT count(*) FROM event_task_phases),
                (SELECT count(*) FROM event_template_pauses), (SELECT count(*) FROM task_actions),
                (SELECT count(*) FROM action_created_tasks), (SELECT count(*) FROM task_timers),
                (SELECT count(*) FROM action_notifications),
                (SELECT count(*) FROM events) + (SELECT count(*) FROM event_templates)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(rows, (0, 0, 0, 0, 0, 0, 0, 2));
    let titles: Vec<(i64, Option<i64>)> =
        sqlx::query_as("SELECT task_id, checked_with FROM task_titles")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(titles, [(other, None)]);
    // The undo still works: the subtask comes back as a task of its own.
    undo_delete_task(&pool, &token, Some(NOW)).await.unwrap();
    let parent: Option<i64> =
        sqlx::query_scalar("SELECT parent_id FROM tasks WHERE title = 'deleted sub'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(parent, None);
}

/// Deleting an old completed task from the list (with "Never") and undoing it brings it
/// back with its day; with "One month" the next run removes it again.
#[sqlx::test]
async fn an_undone_old_task_is_removed_again(pool: PgPool) {
    ready(&pool).await;
    set_keep(&pool, "never", Some(NOW)).await.unwrap();
    let id = put(&pool, "old", Some("2020-05-05 10:00+00"), None).await;
    let token = delete_task(&pool, &handle_of(&pool, id).await)
        .await
        .unwrap();
    assert!(listed(&pool, NOW).await.is_empty());
    undo_delete_task(&pool, &token, Some(NOW)).await.unwrap();
    let found = list(&pool, "UTC", Some(NOW)).await.unwrap();
    assert_eq!(found.tasks[0].completed_on, "2020-05-05");
    sqlx::query("UPDATE instance SET keep_completed = 'month'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(remove_old(&pool, Some(NOW)).await.unwrap(), 1);
    assert_eq!(count(&pool).await, 0);
}
