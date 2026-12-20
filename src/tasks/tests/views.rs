//! Database tests for custom views (VL002), against `view_store::create_view` and
//! `list::list` with `View::Custom`. HTTP-level checks (session, Origin, status
//! codes, redirects, headers, rendering) are in `http/views.rs`. Expected values
//! are the semantics of `design/views.md` ("Custom views") and the checks in
//! `user-stories/VL002-Create-View.md`. Dates are relative to D = 2026-11-08
//! (`now` = [`NOW`], zone `UTC`) unless a test says otherwise.

use sqlx::PgPool;

use super::{
    NOW, UNKNOWN, add, at, bounded, complete_at, insert_tag, sorted_titles, tag_handle,
    titles_in_order,
};
use crate::tasks::{
    custom_views::ViewForm,
    error::TaskError,
    list::list,
    tag_store::{add_task_tag, remove_task_tag},
    view_store::create_view,
    views::View,
};

/// A form with a name, mode `all`, and nothing else set.
pub(super) fn base(name: &str) -> ViewForm<'_> {
    ViewForm {
        name,
        match_mode: "all",
        tags: "",
        start_from: "",
        start_to: "",
        due_from: "",
        due_to: "",
        window_basis: "",
        window_days: "",
    }
}

/// The error code of a result, `"ok"` for success.
pub(super) fn code<T>(r: &Result<T, TaskError>) -> String {
    r.as_ref()
        .map_or_else(|e| e.code().to_owned(), |_| "ok".to_owned())
}

/// Creates a view with a clock that is always a minute after the previous
/// creation, so the 5-per-minute rate never gets in the way. Returns the view's
/// handle.
pub(super) async fn mk(pool: &PgPool, form: &ViewForm<'_>) -> String {
    let existing: i64 = sqlx::query_scalar("SELECT count(*) FROM views")
        .fetch_one(pool)
        .await
        .unwrap();
    let now = NOW - 100_000 + 61 * existing;
    create_view(pool, form, Some(now)).await.unwrap().id
}

/// Adds a task with dates and the given tags (display names).
pub(super) async fn task(
    pool: &PgPool,
    title: &str,
    due: Option<&str>,
    start: Option<&str>,
    tags: &[&str],
) -> (i64, String) {
    let (id, h) = add(pool, title, due, start).await;
    for tag in tags {
        add_task_tag(pool, &h, tag, Some(NOW - 100_000))
            .await
            .unwrap();
    }
    (id, h)
}

/// The sorted titles of the active and completed lists of a custom view at `now` in
/// `zone`.
async fn shows(pool: &PgPool, handle: &str, zone: &str, now: i64) -> (Vec<String>, Vec<String>) {
    let l = list(pool, View::Custom(handle.to_owned()), zone, Some(now))
        .await
        .unwrap();
    assert_eq!(l.view, format!("custom:{handle}"), "the view exists");
    let own = |tasks: &[crate::tasks::api::TaskView]| {
        sorted_titles(tasks)
            .into_iter()
            .map(str::to_owned)
            .collect()
    };
    (own(&l.active), own(&l.completed))
}

/// Active titles of a custom view at [`NOW`] in `UTC`.
pub(super) async fn active(pool: &PgPool, handle: &str) -> Vec<String> {
    shows(pool, handle, "UTC", NOW).await.0
}

/// Number of rows in `views` and in `view_tags`.
async fn view_rows(pool: &PgPool) -> (i64, i64) {
    sqlx::query_as("SELECT (SELECT count(*) FROM views), (SELECT count(*) FROM view_tags)")
        .fetch_one(pool)
        .await
        .unwrap()
}

/// Inserts `n` views directly, created an hour ago, named `old{i}`.
pub(super) async fn seed_views(pool: &PgPool, n: i64) {
    sqlx::query(
        "INSERT INTO views (name, name_key, match_mode, due_from, created_at)
         SELECT 'old' || g, 'old' || g, 'all', DATE '2026-01-01', now() - interval '1 hour'
           FROM generate_series(1, $1::bigint) AS g",
    )
    .bind(n)
    .execute(pool)
    .await
    .unwrap();
}

/// Inserts `n` events directly, created an hour ago, named `event{i}`. They lie far ahead,
/// so the pane never hides them as old ones (EV004).
pub(super) async fn seed_events(pool: &PgPool, n: i64) {
    sqlx::query(
        "INSERT INTO events (name, name_key, start_date, end_date, created_at)
         SELECT 'event' || g, 'event' || g, DATE '2090-12-01', DATE '2090-12-02',
                now() - interval '1 hour'
           FROM generate_series(1, $1::bigint) AS g",
    )
    .bind(n)
    .execute(pool)
    .await
    .unwrap();
}

const D_2: &str = "2026-11-06";
const D_1: &str = "2026-11-07";
const D: &str = "2026-11-08";
const D1: &str = "2026-11-09";
const D2: &str = "2026-11-10";
const D3: &str = "2026-11-11";
const D7: &str = "2026-11-15";
const D8: &str = "2026-11-16";

/// VL002 semantics with `all`: every present condition must hold, and each
/// selected tag is one condition.
#[sqlx::test]
async fn match_all_needs_every_condition(pool: PgPool) {
    task(&pool, "AB", Some(D), Some(D_1), &["A", "B"]).await;
    task(&pool, "A only", Some(D1), None, &["A"]).await;
    task(&pool, "B only", None, None, &["B"]).await;
    task(&pool, "plain due D", Some(D), None, &[]).await;
    let (ta, tb) = (tag_handle(&pool, "A").await, tag_handle(&pool, "B").await);
    let both = format!("{ta} {tb}");

    let v = mk(
        &pool,
        &ViewForm {
            tags: &both,
            ..base("tags A and B")
        },
    )
    .await;
    assert_eq!(active(&pool, &v).await, ["AB"]);
    let v = mk(
        &pool,
        &ViewForm {
            tags: &both,
            due_from: D,
            due_to: D,
            ..base("A B due D")
        },
    )
    .await;
    assert_eq!(active(&pool, &v).await, ["AB"]);
    // The task starts D-1, so a start range of exactly D no longer matches it.
    let v = mk(
        &pool,
        &ViewForm {
            tags: &both,
            due_from: D,
            due_to: D,
            start_from: D,
            start_to: D,
            ..base("A B due D start D")
        },
    )
    .await;
    assert!(active(&pool, &v).await.is_empty());
    let v = mk(
        &pool,
        &ViewForm {
            tags: &both,
            due_from: D,
            due_to: D,
            start_from: D_1,
            start_to: D_1,
            ..base("A B due D start D-1")
        },
    )
    .await;
    assert_eq!(active(&pool, &v).await, ["AB"]);
    // One tag and a date: both must hold.
    let v = mk(
        &pool,
        &ViewForm {
            tags: &ta,
            due_from: D,
            due_to: D,
            ..base("A due D")
        },
    )
    .await;
    assert_eq!(active(&pool, &v).await, ["AB"]);
    // The match-all view of the date only has no tag condition.
    let v = mk(
        &pool,
        &ViewForm {
            due_from: D,
            due_to: D,
            ..base("due D")
        },
    )
    .await;
    assert_eq!(active(&pool, &v).await, ["AB", "plain due D"]);
}

/// VL002 semantics with `any`: at least one present condition must hold, each tag
/// counts as one condition.
#[sqlx::test]
async fn match_any_needs_one_condition(pool: PgPool) {
    task(&pool, "AB", Some(D), Some(D_1), &["A", "B"]).await;
    task(&pool, "A only", Some(D1), None, &["A"]).await;
    task(&pool, "B only", None, None, &["B"]).await;
    task(&pool, "plain due D", Some(D), None, &[]).await;
    task(&pool, "plain due D+3", Some(D3), None, &[]).await;
    task(&pool, "C only", None, None, &["C"]).await;
    let (ta, tb) = (tag_handle(&pool, "A").await, tag_handle(&pool, "B").await);
    let both = format!("{ta} {tb}");

    let v = mk(
        &pool,
        &ViewForm {
            match_mode: "any",
            tags: &both,
            ..base("any A B")
        },
    )
    .await;
    assert_eq!(active(&pool, &v).await, ["A only", "AB", "B only"]);
    let v = mk(
        &pool,
        &ViewForm {
            match_mode: "any",
            due_from: D,
            due_to: D,
            ..base("any due D")
        },
    )
    .await;
    assert_eq!(active(&pool, &v).await, ["AB", "plain due D"]);
    let v = mk(
        &pool,
        &ViewForm {
            match_mode: "any",
            tags: &ta,
            due_from: D,
            due_to: D,
            ..base("any A or due D")
        },
    )
    .await;
    assert_eq!(active(&pool, &v).await, ["A only", "AB", "plain due D"]);
    // Dates only: a start range or the window also count as one condition each.
    let v = mk(
        &pool,
        &ViewForm {
            match_mode: "any",
            start_from: D_1,
            start_to: D_1,
            window_basis: "due",
            window_days: "3",
            ..base("any start or window")
        },
    )
    .await;
    assert_eq!(
        active(&pool, &v).await,
        ["A only", "AB", "plain due D", "plain due D+3"]
    );
}

/// VL002: "date into the future" with basis `due` and 7 days matches tasks due D,
/// D+3 and D+7, and not D-1 (overdue), D+8 or a task without a due date; the same
/// for the start date; 365 days works; no condition is added for the other date.
#[sqlx::test]
async fn window_is_today_through_today_plus_n(pool: PgPool) {
    for (title, due) in [
        ("due-1", Some(D_1)),
        ("due0", Some(D)),
        ("due3", Some(D3)),
        ("due7", Some(D7)),
        ("due8", Some(D8)),
        ("due365", Some("2027-11-08")),
        ("due366", Some("2027-11-09")),
        ("undated", None),
    ] {
        task(&pool, title, due, None, &[]).await;
    }
    for (title, start) in [
        ("start-1", D_1),
        ("start0", D),
        ("start3", D3),
        ("start7", D7),
        ("start8", D8),
    ] {
        task(&pool, title, None, Some(start), &[]).await;
    }
    let v = mk(
        &pool,
        &ViewForm {
            window_basis: "due",
            window_days: "7",
            ..base("due 7")
        },
    )
    .await;
    assert_eq!(active(&pool, &v).await, ["due0", "due3", "due7"]);
    let v = mk(
        &pool,
        &ViewForm {
            window_basis: "start",
            window_days: "7",
            ..base("start 7")
        },
    )
    .await;
    assert_eq!(active(&pool, &v).await, ["start0", "start3", "start7"]);
    let v = mk(
        &pool,
        &ViewForm {
            window_basis: "due",
            window_days: "1",
            ..base("due 1")
        },
    )
    .await;
    assert_eq!(active(&pool, &v).await, ["due0"]);
    let v = mk(
        &pool,
        &ViewForm {
            window_basis: "due",
            window_days: "365",
            ..base("due 365")
        },
    )
    .await;
    let got = active(&pool, &v).await;
    assert_eq!(got, ["due0", "due3", "due365", "due7", "due8"]);
}

/// VL002: the window moves with today: the same stored dates give different
/// results in two zones near midnight.
#[sqlx::test]
async fn window_moves_with_the_zone(pool: PgPool) {
    task(&pool, "due D", Some(D), None, &[]).await;
    task(&pool, "due D+1", Some(D1), None, &[]).await;
    task(&pool, "due D+2", Some(D2), None, &[]).await;
    let v = mk(
        &pool,
        &ViewForm {
            window_basis: "due",
            window_days: "1",
            ..base("next day")
        },
    )
    .await;
    // 23:30 UTC on D is 12:30 on D+1 in Auckland (UTC+13 in November).
    let late = at(&pool, "2026-11-08 23:30+00").await;
    let (utc, _) = shows(&pool, &v, "UTC", late).await;
    assert_eq!(utc, ["due D", "due D+1"]);
    let (nz, _) = shows(&pool, &v, "Pacific/Auckland", late).await;
    assert_eq!(nz, ["due D+1", "due D+2"]);
    let (la, _) = shows(&pool, &v, "America/Los_Angeles", late).await;
    assert_eq!(la, ["due D", "due D+1"]);
}

/// VL002: the completed-today area uses the view's conditions: a task completed
/// today that meets them is in `completed`, one completed yesterday is in neither,
/// a completed task is not in `active`, and a completed task that does not meet
/// the conditions is not shown.
#[sqlx::test]
async fn completed_area_uses_the_conditions(pool: PgPool) {
    task(&pool, "open", Some(D1), None, &["W"]).await;
    let (done_today, _) = task(&pool, "done today", Some(D1), None, &["W"]).await;
    complete_at(&pool, done_today, "2026-11-08 08:00+00").await;
    let (done_old, _) = task(&pool, "done yesterday", Some(D1), None, &["W"]).await;
    complete_at(&pool, done_old, "2026-11-07 12:00+00").await;
    let (other, _) = task(&pool, "done elsewhere", Some(D8), None, &["W"]).await;
    complete_at(&pool, other, "2026-11-08 08:00+00").await;
    let w = tag_handle(&pool, "W").await;
    let v = mk(
        &pool,
        &ViewForm {
            tags: &w,
            window_basis: "due",
            window_days: "7",
            ..base("window and tag")
        },
    )
    .await;
    let (act, done) = shows(&pool, &v, "UTC", NOW).await;
    assert_eq!(act, ["open"]);
    assert_eq!(done, ["done today"]);
    // With `any` the tag alone is enough: both tagged tasks completed today show.
    let v = mk(
        &pool,
        &ViewForm {
            match_mode: "any",
            tags: &w,
            window_basis: "due",
            window_days: "7",
            ..base("any window or tag")
        },
    )
    .await;
    let (act, done) = shows(&pool, &v, "UTC", NOW).await;
    assert_eq!(act, ["open"]);
    assert_eq!(done, ["done elsewhere", "done today"]);
}

/// VL002: ranges are inclusive at both ends: only `from` means on or after, only
/// `to` on or before, both the same day exactly that day; a task without that
/// date never matches; the same for the start range.
#[sqlx::test]
async fn ranges_are_inclusive_and_need_the_date(pool: PgPool) {
    for (title, date) in [
        ("d-2", D_2),
        ("d-1", D_1),
        ("d0", D),
        ("d+1", D1),
        ("d+2", D2),
    ] {
        task(&pool, title, Some(date), None, &[]).await;
        task(&pool, &format!("s{title}"), None, Some(date), &[]).await;
    }
    task(&pool, "undated", None, None, &[]).await;
    for (due_from, due_to, want) in [
        (D, "", vec!["d+1", "d+2", "d0"]),
        ("", D, vec!["d-1", "d-2", "d0"]),
        (D, D, vec!["d0"]),
        (D_1, D1, vec!["d+1", "d-1", "d0"]),
        (D1, D1, vec!["d+1"]),
        ("2026-11-20", "", vec![]),
    ] {
        let v = mk(
            &pool,
            &ViewForm {
                due_from,
                due_to,
                ..base(&format!("due {due_from}..{due_to}"))
            },
        )
        .await;
        assert_eq!(
            active(&pool, &v).await,
            want,
            "due {due_from:?}..{due_to:?}"
        );
        let v = mk(
            &pool,
            &ViewForm {
                start_from: due_from,
                start_to: due_to,
                ..base(&format!("start {due_from}..{due_to}"))
            },
        )
        .await;
        let want_start: Vec<String> = want.iter().map(|t| format!("s{t}")).collect();
        assert_eq!(
            active(&pool, &v).await,
            want_start,
            "start {due_from:?}..{due_to:?}"
        );
    }
}

/// VL002: a custom view adds no implicit rule: a view with only a tag shows a task
/// with a future start date, an overdue one, and one with no dates.
#[sqlx::test]
async fn a_view_has_no_implicit_rules(pool: PgPool) {
    task(
        &pool,
        "future start",
        Some("2026-12-31"),
        Some("2026-12-01"),
        &["T"],
    )
    .await;
    task(&pool, "overdue", Some("2026-01-01"), None, &["T"]).await;
    task(&pool, "no dates", None, None, &["T"]).await;
    task(&pool, "untagged", None, None, &[]).await;
    let t = tag_handle(&pool, "T").await;
    let v = mk(
        &pool,
        &ViewForm {
            tags: &t,
            ..base("only a tag")
        },
    )
    .await;
    assert_eq!(
        active(&pool, &v).await,
        ["future start", "no dates", "overdue"]
    );
}

/// VL002: `custom:<own handle>` shows the view's tasks, newest first; `list`
/// returns the views (name and handle, oldest first) for the pane in every
/// view; a view with 500 matching tasks returns 500 rows, with 501 only 500.
#[sqlx::test]
async fn own_view_lists_its_tasks_and_names_for_the_pane(pool: PgPool) {
    let (_, h1) = add(&pool, "older", Some(D), None).await;
    let (_, h2) = add(&pool, "newer", Some(D), None).await;
    sqlx::query(
        "UPDATE tasks SET created_at = now() - interval '1 day' WHERE public_id = $1::uuid",
    )
    .bind(&h1)
    .execute(&pool)
    .await
    .unwrap();
    let _ = h2;
    let v1 = mk(
        &pool,
        &ViewForm {
            due_from: D,
            due_to: D,
            ..base("First view")
        },
    )
    .await;
    let v2 = mk(
        &pool,
        &ViewForm {
            due_from: D1,
            ..base("Second view")
        },
    )
    .await;
    let l = list(&pool, View::Custom(v1.clone()), "UTC", Some(NOW))
        .await
        .unwrap();
    assert_eq!(titles_in_order(&l.active), ["newer", "older"]);
    assert_eq!(l.view, format!("custom:{v1}"));
    let pane: Vec<(&str, &str)> = l
        .views
        .iter()
        .map(|v| (v.id.as_str(), v.name.as_str()))
        .collect();
    assert_eq!(
        pane,
        [(v1.as_str(), "First view"), (v2.as_str(), "Second view")]
    );
    for view in [View::Today, View::Tomorrow, View::All] {
        let l = list(&pool, view, "UTC", Some(NOW)).await.unwrap();
        assert_eq!(l.views.len(), 2);
    }
    // 501 matching tasks: only 500 rows.
    let (tag_id, bulk_handle) = insert_tag(&pool, "bulk").await;
    sqlx::query(
        "INSERT INTO tasks (title, created_at)
         SELECT 'bulk ' || g, now() - interval '1 hour' - g * interval '1 second'
           FROM generate_series(1, 501) g",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO task_tags (task_id, tag_id) SELECT id, $1 FROM tasks WHERE title LIKE 'bulk %'")
        .bind(tag_id)
        .execute(&pool)
        .await
        .unwrap();
    let vb = mk(
        &pool,
        &ViewForm {
            tags: &bulk_handle,
            ..base("Bulk")
        },
    )
    .await;
    let l = list(&pool, View::Custom(vb), "UTC", Some(NOW))
        .await
        .unwrap();
    assert_eq!(l.active.len(), super::LIST_LIMIT);
    assert_eq!(l.active[0].title, "bulk 1", "the newest rows are kept");
}

/// VL002 unknown handle: `custom:<valid UUID that no view has>` gives the same
/// result as `zzz` (Today); numbers, database ids, braces, other case, a 1 MB value,
/// SQL text and an extra `user_id` argument behave as Today with no error.
#[sqlx::test]
async fn unknown_view_handle_is_today_like_zzz(pool: PgPool) {
    task(&pool, "secret", Some(D), None, &[]).await;
    let view = mk(
        &pool,
        &ViewForm {
            due_from: D1,
            due_to: D1,
            ..base("A-secret-view")
        },
    )
    .await;
    let view_id: i64 = sqlx::query_scalar("SELECT id FROM views")
        .fetch_one(&pool)
        .await
        .unwrap();
    let list_of = |raw: String| {
        let pool = pool.clone();
        async move {
            list(&pool, View::parse(&raw), "UTC", Some(NOW))
                .await
                .unwrap()
        }
    };
    let zzz = list_of("zzz".into()).await;
    assert_eq!(sorted_titles(&zzz.active), ["secret"]);
    assert_eq!(zzz.view, "today");
    let unknown = list_of(format!("custom:{UNKNOWN}")).await;
    assert_eq!(unknown, zzz);
    let huge = format!("custom:{}", "a".repeat(1 << 20));
    for raw in [
        "custom:1".to_owned(),
        format!("custom:{view_id}"),
        format!("custom:{{{view}}}"),
        format!("CUSTOM:{view}"),
        format!("custom:{view} "),
        format!("custom:{view}&user_id=1"),
        format!("custom:{view}\0"),
        "custom:'; DROP TABLE views;--".to_owned(),
        format!("tag:{view}"),
        huge,
    ] {
        assert_eq!(list_of(raw.clone()).await, zzz, "{:?}", raw.len());
    }
    // Called with the `View::Custom` value directly for an unknown handle.
    let direct = list(&pool, View::Custom(UNKNOWN.to_owned()), "UTC", Some(NOW))
        .await
        .unwrap();
    assert_eq!(direct, zzz);
    // The real view opens (it matches nothing today).
    assert!(active(&pool, &view).await.is_empty());
}

/// VL002 unknown tag handle: `create_view` with a valid UUID that no tag has is
/// `tag_gone` and writes no row, also when the other tags exist; `tag=1`, database
/// ids and malformed values too, and the result equals that for a malformed value.
/// A direct insert into `view_tags` with a view or tag id that does not exist is
/// rejected by the foreign key.
#[sqlx::test]
async fn unknown_tag_handles_cannot_build_a_view(pool: PgPool) {
    let (real_id, real) = insert_tag(&pool, "RealTag").await;
    let before = view_rows(&pool).await;
    let real_and_unknown = format!("{real} {UNKNOWN}");
    let unknown = create_view(
        &pool,
        &ViewForm {
            tags: UNKNOWN,
            ..base("ghost")
        },
        None,
    )
    .await;
    let mixed = create_view(
        &pool,
        &ViewForm {
            tags: &real_and_unknown,
            ..base("ghost 2")
        },
        None,
    )
    .await;
    let malformed = create_view(
        &pool,
        &ViewForm {
            tags: "not-a-handle",
            ..base("ghost 3")
        },
        None,
    )
    .await;
    assert_eq!(code(&unknown), "tag_gone");
    assert_eq!(code(&mixed), "tag_gone");
    assert_eq!(
        unknown.unwrap_err().to_string(),
        malformed.unwrap_err().to_string()
    );
    let db_id = real_id.to_string();
    for raw in [
        "1",
        db_id.as_str(),
        "x",
        "'; DROP TABLE tags;--",
        &format!("{{{real}}}"),
        &format!("{real}\0"),
    ] {
        let r = create_view(
            &pool,
            &ViewForm {
                tags: raw,
                ..base("ghost 4")
            },
            None,
        )
        .await;
        assert_eq!(code(&r), "tag_gone", "{raw:?}");
    }
    assert_eq!(view_rows(&pool).await, before);
    // The foreign keys are the second layer.
    let view = mk(
        &pool,
        &ViewForm {
            due_from: D,
            ..base("A view")
        },
    )
    .await;
    let view_id: i64 = sqlx::query_scalar("SELECT id FROM views WHERE public_id = $1::uuid")
        .bind(view)
        .fetch_one(&pool)
        .await
        .unwrap();
    for (v, t) in [(view_id, 987_654), (987_654, real_id)] {
        let r = sqlx::query("INSERT INTO view_tags (view_id, tag_id) VALUES ($1, $2)")
            .bind(v)
            .bind(t)
            .execute(&pool)
            .await;
        assert!(r.is_err(), "view {v} tag {t}");
    }
    let r = sqlx::query("INSERT INTO view_tags (view_id, tag_id) VALUES ($1, $2)")
        .bind(view_id)
        .bind(real_id)
        .execute(&pool)
        .await;
    assert!(r.is_ok());
    // A tag that a view uses cannot be deleted.
    let r = sqlx::query("DELETE FROM tags WHERE id = $1")
        .bind(real_id)
        .execute(&pool)
        .await;
    assert!(r.is_err());
}

/// Forms that break one rule each, with the code they must give, for creating (VL002)
/// and changing (VL005) a view. `t` is an existing tag, `long_name` has 51
/// characters, `eleven` is eleven tag handles.
pub(super) fn refused_forms<'a>(
    t: &'a str,
    long_name: &'a str,
    eleven: &'a str,
) -> Vec<(ViewForm<'a>, &'static str)> {
    vec![
        (base("empty"), "view_empty"),
        (base("   "), "view_name_empty"),
        (
            ViewForm {
                tags: t,
                ..base(long_name)
            },
            "view_name_long",
        ),
        (
            ViewForm {
                tags: t,
                ..base("a\nb")
            },
            "view_name_chars",
        ),
        (
            ViewForm {
                tags: t,
                ..base("a\u{202E}b")
            },
            "view_name_chars",
        ),
        (
            ViewForm {
                tags: t,
                ..base("a\u{200B}b")
            },
            "view_name_chars",
        ),
        (
            ViewForm {
                tags: t,
                match_mode: "all OR 1=1",
                ..base("m")
            },
            "view_mode",
        ),
        (
            ViewForm {
                tags: t,
                match_mode: "ALL",
                ..base("m")
            },
            "view_mode",
        ),
        (
            ViewForm {
                tags: t,
                match_mode: "",
                ..base("m")
            },
            "view_mode",
        ),
        (
            ViewForm {
                window_basis: "due; DROP TABLE tasks",
                window_days: "7",
                ..base("w")
            },
            "view_window",
        ),
        (
            ViewForm {
                window_basis: "due",
                window_days: "1; select pg_sleep(60)",
                ..base("w")
            },
            "view_window",
        ),
        (
            ViewForm {
                window_basis: "due",
                window_days: "0",
                ..base("w")
            },
            "view_window",
        ),
        (
            ViewForm {
                window_basis: "due",
                window_days: "366",
                ..base("w")
            },
            "view_window",
        ),
        (
            ViewForm {
                window_basis: "due",
                window_days: "2147483647",
                ..base("w")
            },
            "view_window",
        ),
        (
            ViewForm {
                window_basis: "due",
                window_days: "99999999999",
                ..base("w")
            },
            "view_window",
        ),
        (
            ViewForm {
                window_basis: "due",
                window_days: "\u{FF11}\u{FF10}",
                ..base("w")
            },
            "view_window",
        ),
        (
            ViewForm {
                window_basis: "Due",
                window_days: "7",
                ..base("w")
            },
            "view_window",
        ),
        (
            ViewForm {
                window_basis: "due",
                ..base("w")
            },
            "view_window",
        ),
        (
            ViewForm {
                tags: t,
                window_days: "7",
                ..base("w")
            },
            "view_window",
        ),
        (
            ViewForm {
                due_from: "2026-01-01'; --",
                ..base("d")
            },
            "date_invalid",
        ),
        (
            ViewForm {
                due_from: "2026-02-30",
                ..base("d")
            },
            "date_invalid",
        ),
        (
            ViewForm {
                start_to: "1999-12-31",
                ..base("d")
            },
            "date_range",
        ),
        (
            ViewForm {
                due_to: "2101-01-01",
                ..base("d")
            },
            "date_range",
        ),
        (
            ViewForm {
                due_from: D1,
                due_to: D,
                ..base("d")
            },
            "date_order",
        ),
        (
            ViewForm {
                start_from: D1,
                start_to: D,
                ..base("d")
            },
            "date_order",
        ),
        (
            ViewForm {
                tags: eleven,
                ..base("t")
            },
            "view_tags",
        ),
        (
            ViewForm {
                tags: "'; DROP TABLE tags;--",
                ..base("t")
            },
            "tag_gone",
        ),
    ]
}

/// VL002-A4, A9: hostile values sent to `create_view` are rejected with their code
/// and write nothing.
#[sqlx::test]
async fn hostile_values_are_rejected_and_write_nothing(pool: PgPool) {
    let (_, t) = insert_tag(&pool, "T").await;
    let before = view_rows(&pool).await;
    let long_name = "n".repeat(51);
    let eleven: String = (1..=11)
        .map(|i| format!("00000000-0000-4000-8000-{i:012x}"))
        .collect::<Vec<_>>()
        .join(" ");
    let cases = refused_forms(&t, &long_name, &eleven);
    for (form, want) in &cases {
        let r = create_view(&pool, form, None).await;
        assert_eq!(code(&r), *want, "{:?}", form.name);
    }
    assert_eq!(view_rows(&pool).await, before);
    // Same tag twice counts once; ten tags are fine.
    let doubled = format!("{t} {t}");
    assert!(
        create_view(
            &pool,
            &ViewForm {
                tags: &doubled,
                ..base("dup")
            },
            Some(NOW)
        )
        .await
        .is_ok()
    );
    let links: i64 = sqlx::query_scalar("SELECT count(*) FROM view_tags")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(links, 1);
}

/// VL002-A4: a name with SQL text is stored as text; the view lists and evaluates
/// normally and `views`, `tasks` and `tags` still exist afterwards.
#[sqlx::test]
async fn sql_text_in_a_name_is_just_data(pool: PgPool) {
    task(&pool, "tagged", Some(D), None, &["T"]).await;
    let t = tag_handle(&pool, "T").await;
    for (i, name) in [
        "'; DROP TABLE views;--",
        "\"; DELETE FROM tasks; --",
        "<script>alert(1)</script>",
        "javascript:alert(1)",
        "../../login",
    ]
    .into_iter()
    .enumerate()
    {
        let v = mk(
            &pool,
            &ViewForm {
                tags: &t,
                due_from: D,
                ..base(name)
            },
        )
        .await;
        let l = list(&pool, View::Custom(v), "UTC", Some(NOW))
            .await
            .unwrap();
        assert_eq!(sorted_titles(&l.active), ["tagged"]);
        assert_eq!(l.views.len(), i + 1);
        assert_eq!(l.views[i].name, name);
    }
    for table in [
        "views",
        "tasks",
        "tags",
        "view_tags",
        "task_tags",
        "instance",
    ] {
        let exists: i64 =
            sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(exists >= 1, "{table}");
    }
}

/// VL002: names are unique ignoring case and surrounding space (`view_name_taken`).
#[sqlx::test]
async fn view_names_are_unique_ignoring_case(pool: PgPool) {
    let form = ViewForm {
        due_from: D,
        ..base("Work")
    };
    mk(&pool, &form).await;
    for name in ["Work", "work", "WORK", "  work  "] {
        let r = create_view(
            &pool,
            &ViewForm {
                due_from: D,
                ..base(name)
            },
            Some(NOW),
        )
        .await;
        assert_eq!(code(&r), "view_name_taken", "{name:?}");
    }
    let again = create_view(&pool, &form, Some(NOW)).await;
    assert_eq!(code(&again), "view_name_taken");
}

/// VL002: 20 views, the 21st is `view_limit`; 5 per rolling minute, the
/// 6th is `view_rate` and a creation a minute later works again.
#[sqlx::test]
async fn view_limit_and_rate(pool: PgPool) {
    seed_views(&pool, 20).await;
    let before = view_rows(&pool).await;
    let r = create_view(
        &pool,
        &ViewForm {
            due_from: D,
            ..base("21st")
        },
        None,
    )
    .await;
    assert_eq!(code(&r), "view_limit");
    assert_eq!(view_rows(&pool).await, before);

    // Start the rate part from an empty table.
    sqlx::query("DELETE FROM views")
        .execute(&pool)
        .await
        .unwrap();
    for i in 0..5 {
        create_view(
            &pool,
            &ViewForm {
                due_from: D,
                ..base(&format!("v{i}"))
            },
            Some(NOW),
        )
        .await
        .unwrap();
    }
    let before = view_rows(&pool).await;
    let r = create_view(
        &pool,
        &ViewForm {
            due_from: D,
            ..base("6th")
        },
        Some(NOW + 30),
    )
    .await;
    assert_eq!(code(&r), "view_rate");
    assert_eq!(view_rows(&pool).await, before);
    let r = create_view(
        &pool,
        &ViewForm {
            due_from: D,
            ..base("6th")
        },
        Some(NOW + 61),
    )
    .await;
    assert!(r.is_ok());
}

/// VL002-A7: 30 concurrent creates at 19 views end with exactly 20.
#[sqlx::test]
async fn concurrent_creates_at_19_views_end_with_exactly_20(pool: PgPool) {
    seed_views(&pool, 19).await;
    let results = bounded(async {
        let mut joins = Vec::new();
        for i in 0..30 {
            let pool = pool.clone();
            joins.push(tokio::spawn(async move {
                create_view(
                    &pool,
                    &ViewForm {
                        due_from: D,
                        ..base(&format!("new {i}"))
                    },
                    None,
                )
                .await
                .map(|_| ())
            }));
        }
        let mut out = Vec::new();
        for j in joins {
            out.push(j.await.unwrap());
        }
        out
    })
    .await;
    for r in &results {
        assert!(
            matches!(code(r).as_str(), "ok" | "view_limit"),
            "{}",
            code(r)
        );
    }
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    let total: i64 = sqlx::query_scalar("SELECT count(*) FROM views")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(total, 20);
}

/// VL002-A7: 30 concurrent creates of `Work`, `work` and `WORK` end with one view,
/// the rest `view_name_taken`, and no server error; the same for `İstanbul` and
/// `istanbul`, which follow the lowercase rule (two different keys).
#[sqlx::test]
async fn concurrent_creates_of_one_name_make_one_view(pool: PgPool) {
    let results = bounded(async {
        let mut joins = Vec::new();
        for i in 0..30 {
            let pool = pool.clone();
            joins.push(tokio::spawn(async move {
                let name = ["Work", "work", "WORK"][i % 3];
                create_view(
                    &pool,
                    &ViewForm {
                        due_from: D,
                        ..base(name)
                    },
                    Some(NOW),
                )
                .await
                .map(|_| ())
            }));
        }
        let mut out = Vec::new();
        for j in joins {
            out.push(j.await.unwrap());
        }
        out
    })
    .await;
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    for r in results.iter().filter(|r| r.is_err()) {
        assert_eq!(code(r), "view_name_taken");
    }
    let total: i64 = sqlx::query_scalar("SELECT count(*) FROM views")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(total, 1);

    let results = bounded(async {
        let mut joins = Vec::new();
        for i in 0..30 {
            let pool = pool.clone();
            joins.push(tokio::spawn(async move {
                let name = ["\u{0130}stanbul", "istanbul", "\u{0130}STANBUL", "ISTANBUL"][i % 4];
                create_view(
                    &pool,
                    &ViewForm {
                        due_from: D,
                        ..base(name)
                    },
                    Some(NOW),
                )
                .await
                .map(|_| ())
            }));
        }
        let mut out = Vec::new();
        for j in joins {
            out.push(j.await.unwrap());
        }
        out
    })
    .await;
    for r in &results {
        assert!(
            matches!(code(r).as_str(), "ok" | "view_name_taken"),
            "{}",
            code(r)
        );
    }
    let keys: Vec<String> = sqlx::query_scalar("SELECT name_key FROM views")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(keys.len(), 3, "work plus two istanbul keys: {keys:?}");
    assert_ne!(keys[1], keys[2]);
}

/// VL002-A9: a failing create (bad tag handle, `view_limit`, a bad date, a taken
/// name) leaves no view and no link.
#[sqlx::test]
async fn a_failing_create_leaves_no_view_and_no_link(pool: PgPool) {
    let (_, own) = insert_tag(&pool, "Own").await;
    let both = format!("{own} {UNKNOWN}");
    let before = view_rows(&pool).await;
    for (form, want) in [
        (
            ViewForm {
                tags: &both,
                ..base("bad handle")
            },
            "tag_gone",
        ),
        (
            ViewForm {
                tags: &own,
                due_from: "2026-02-30",
                ..base("bad date")
            },
            "date_invalid",
        ),
        (
            ViewForm {
                tags: &own,
                due_from: D1,
                due_to: D,
                ..base("bad order")
            },
            "date_order",
        ),
    ] {
        assert_eq!(code(&create_view(&pool, &form, None).await), want);
    }
    assert_eq!(view_rows(&pool).await, before);
    // A taken name leaves no extra link.
    let first = ViewForm {
        tags: &own,
        ..base("Same")
    };
    create_view(&pool, &first, Some(NOW)).await.unwrap();
    let after_first = view_rows(&pool).await;
    assert_eq!(after_first, (before.0 + 1, before.1 + 1));
    let r = create_view(
        &pool,
        &ViewForm {
            tags: &own,
            ..base("same")
        },
        Some(NOW),
    )
    .await;
    assert_eq!(code(&r), "view_name_taken");
    assert_eq!(view_rows(&pool).await, after_first);
    // view_limit with a tag leaves no link either.
    let (_, tag) = insert_tag(&pool, "T").await;
    seed_views(&pool, 20).await;
    let before = view_rows(&pool).await;
    let r = create_view(
        &pool,
        &ViewForm {
            tags: &tag,
            ..base("over")
        },
        None,
    )
    .await;
    assert_eq!(code(&r), "view_limit");
    assert_eq!(view_rows(&pool).await, before);
}

/// VL002 / TA001: a view that uses a tag keeps the tag when the last task link of
/// that tag is removed, and the view still evaluates (to nothing).
#[sqlx::test]
async fn a_tag_used_by_a_view_survives_losing_its_tasks(pool: PgPool) {
    let (_, h) = task(&pool, "tagged", None, None, &["Keep"]).await;
    let keep = tag_handle(&pool, "Keep").await;
    let v = mk(
        &pool,
        &ViewForm {
            tags: &keep,
            ..base("keeps")
        },
    )
    .await;
    assert_eq!(active(&pool, &v).await, ["tagged"]);
    remove_task_tag(&pool, &h, &keep).await.unwrap();
    let names: Vec<String> = sqlx::query_scalar("SELECT name FROM tags")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(names, ["Keep"]);
    assert!(active(&pool, &v).await.is_empty());
    // The tag still counts in the pane.
    let l = list(&pool, View::All, "UTC", Some(NOW)).await.unwrap();
    assert_eq!(l.tags.len(), 1);
    // Adding it again by name reuses it (no second tag).
    add_task_tag(&pool, &h, "keep", None).await.unwrap();
    assert_eq!(active(&pool, &v).await, ["tagged"]);
}

/// VL002 / views.md: the create form is prefilled from a custom view with `all`:
/// its tags, and a start or due date only when that range is one exact day; open
/// or longer ranges and the window are not prefilled; `any` prefills nothing.
#[sqlx::test]
async fn prefill_from_a_custom_view(pool: PgPool) {
    task(&pool, "x", None, None, &["Alpha", "Beta"]).await;
    let (alpha, beta) = (
        tag_handle(&pool, "Alpha").await,
        tag_handle(&pool, "Beta").await,
    );
    let both = format!("{alpha} {beta}");
    let prefill = |view: String| {
        let pool = pool.clone();
        async move {
            list(&pool, View::Custom(view), "UTC", Some(NOW))
                .await
                .unwrap()
                .prefill
        }
    };
    let v = mk(
        &pool,
        &ViewForm {
            tags: &both,
            due_from: D,
            due_to: D,
            start_from: D_1,
            start_to: D_1,
            ..base("exact")
        },
    )
    .await;
    let p = prefill(v).await;
    let mut names: Vec<&str> = p.tags.iter().map(|t| t.name.as_str()).collect();
    names.sort_unstable();
    assert_eq!(names, ["Alpha", "Beta"]);
    assert_eq!(p.due_date.as_deref(), Some(D));
    assert_eq!(p.start_date.as_deref(), Some(D_1));
    let v = mk(
        &pool,
        &ViewForm {
            tags: &alpha,
            due_from: D,
            due_to: D1,
            start_from: D_1,
            window_basis: "due",
            window_days: "7",
            ..base("ranges")
        },
    )
    .await;
    let p = prefill(v).await;
    assert_eq!(p.tags.len(), 1);
    assert_eq!((p.due_date, p.start_date), (None, None));
    let v = mk(
        &pool,
        &ViewForm {
            match_mode: "any",
            tags: &both,
            due_from: D,
            due_to: D,
            ..base("any")
        },
    )
    .await;
    let p = prefill(v).await;
    assert!(p.tags.is_empty() && p.due_date.is_none() && p.start_date.is_none());
    // The default views prefill nothing through the server.
    let l = list(&pool, View::All, "UTC", Some(NOW)).await.unwrap();
    assert_eq!(l.prefill, crate::tasks::api::Prefill::default());
}

/// VL002 (prefill, normal rules): a tampered date or an unknown tag handle in a
/// create is rejected by the normal rules (`date_*`, `tag_gone`) and writes nothing.
#[sqlx::test]
async fn tampered_prefill_is_rejected_by_create(pool: PgPool) {
    use crate::tasks::service::{NewTask, create};
    let before = super::count(&pool).await;
    for (due, start, tags, want) in [
        ("2026-02-30", "", "", "date_invalid"),
        ("2101-01-01", "", "", "date_range"),
        ("2026-11-01", "2026-11-02", "", "date_order"),
        ("", "", UNKNOWN, "tag_gone"),
        ("", "", "1", "tag_gone"),
    ] {
        let new = NewTask {
            title: "x",
            due,
            start,
            tags,
            recur: Default::default(),
            remind: "",
        };
        let r = create(&pool, &new, None).await;
        assert_eq!(code(&r), want);
    }
    assert_eq!(super::count(&pool).await, before);
}

/// VL002 (second layer): the database constraints reject inconsistent view rows
/// even by a direct insert: a window with one half, a range with from after to,
/// days out of range, an unknown mode, dates out of range, and a duplicate name key.
#[sqlx::test]
async fn database_checks_back_up_the_rules(pool: PgPool) {
    let try_insert = |columns: &'static str, values: &'static str| {
        let pool = pool.clone();
        async move {
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "INSERT INTO views (name, name_key, match_mode, {columns})
                 VALUES ('v', 'v' || random()::text, 'all', {values})"
            )))
            .execute(&pool)
            .await
        }
    };
    assert!(try_insert("due_from", "DATE '2026-01-01'").await.is_ok());
    for (columns, values) in [
        ("window_basis", "'due'"),
        ("window_days", "7"),
        ("window_basis, window_days", "'due', 0"),
        ("window_basis, window_days", "'due', 366"),
        ("window_basis, window_days", "'both', 7"),
        ("due_from, due_to", "DATE '2026-02-02', DATE '2026-02-01'"),
        (
            "start_from, start_to",
            "DATE '2026-02-02', DATE '2026-02-01'",
        ),
        ("due_from", "DATE '1999-12-31'"),
        ("start_to", "DATE '2101-01-01'"),
    ] {
        let r = try_insert(columns, values).await;
        assert!(r.is_err(), "{columns} = {values}");
    }
    let r = sqlx::query(
        "INSERT INTO views (name, name_key, match_mode, due_from)
         VALUES ('x', 'x', 'xor', DATE '2026-01-01')",
    )
    .execute(&pool)
    .await;
    assert!(r.is_err());
    for name in ["", &"n".repeat(51)] {
        let r = sqlx::query(
            "INSERT INTO views (name, name_key, match_mode, due_from)
             VALUES ($1, 'k', 'all', DATE '2026-01-01')",
        )
        .bind(name)
        .execute(&pool)
        .await;
        assert!(r.is_err(), "{:?}", name.len());
    }
    let dup = |name: &'static str| {
        let pool = pool.clone();
        async move {
            sqlx::query(
                "INSERT INTO views (name, name_key, match_mode, due_from)
                 VALUES ($1, 'same-key', 'all', DATE '2026-01-01')",
            )
            .bind(name)
            .execute(&pool)
            .await
        }
    };
    assert!(dup("one").await.is_ok());
    assert!(dup("two").await.is_err(), "UNIQUE (name_key)");
}
