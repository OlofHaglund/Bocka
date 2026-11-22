//! Database tests for listing tasks (TK002) and the views (VL001), against
//! `service::list` and `timezone::resolve`. Dates are relative to D = today in
//! the zone used; with [`NOW`] (2026-11-08 12:00 UTC) and zone `UTC` that is
//! D = 2026-11-08.

use sqlx::PgPool;

use super::{
    LIST_LIMIT, NOW, add, at, complete_at, create, seed, seed_completed, sorted_titles,
    titles_in_order,
};
use crate::tasks::{api::TaskList, list::list, timezone, views::View};

/// D-3 .. D+5 for D = 2026-11-08.
const D_3: &str = "2026-11-05";
const D_1: &str = "2026-11-07";
const D: &str = "2026-11-08";
const D1: &str = "2026-11-09";
const D2: &str = "2026-11-10";
const D5: &str = "2026-11-13";

/// Completed earlier today (UTC) and yesterday, relative to [`NOW`].
const TODAY_AM: &str = "2026-11-08 08:00+00";
const YESTERDAY: &str = "2026-11-07 12:00+00";

/// Lists `view` at [`NOW`] in zone `UTC`.
async fn at_now(pool: &PgPool, view: View) -> TaskList {
    list(pool, view, "UTC", Some(NOW)).await.unwrap()
}

// -------------------------------------------------------------- TK002 basics

/// TK002: with three tasks in the database the list contains exactly those three,
/// in every view that has no date rule.
#[sqlx::test]
async fn list_contains_exactly_the_tasks_there_are(pool: PgPool) {
    for t in ["t1", "t2", "t3"] {
        create(&pool, t, "", "", None).await.unwrap();
    }
    let all = list(&pool, View::All, "UTC", None).await.unwrap();
    assert_eq!(sorted_titles(&all.active), ["t1", "t2", "t3"]);
    assert!(all.completed.is_empty());
}

/// TK002: an instance without tasks gets empty lists in every default view (not an
/// error), and still gets today's date.
#[sqlx::test]
async fn list_of_an_empty_instance_is_empty(pool: PgPool) {
    for view in View::DEFAULTS {
        let l = at_now(&pool, view.clone()).await;
        assert!(l.active.is_empty() && l.completed.is_empty());
        assert_eq!(l.today, D);
        assert!(l.views.is_empty() && l.tags.is_empty());
    }
}

/// TK002 user story: newest first.
#[sqlx::test]
async fn list_is_newest_first(pool: PgPool) {
    seed(&pool, 3, "t").await; // "t 1" is the newest, "t 3" the oldest
    let l = list(&pool, View::All, "UTC", None).await.unwrap();
    assert_eq!(titles_in_order(&l.active), ["t 1", "t 2", "t 3"]);
}

/// TK002 user story: the same `created_at` is ordered by id, descending.
#[sqlx::test]
async fn equal_timestamps_are_ordered_by_id_descending(pool: PgPool) {
    for t in ["first", "second", "third"] {
        sqlx::query("INSERT INTO tasks (title, created_at) VALUES ($1, '2026-01-01 12:00:00+00')")
            .bind(t)
            .execute(&pool)
            .await
            .unwrap();
    }
    let l = list(&pool, View::All, "UTC", None).await.unwrap();
    assert_eq!(titles_in_order(&l.active), ["third", "second", "first"]);
}

/// TK002-A4: 500 active tasks are all returned; with 501 rows only the newest
/// 500; completed tasks are not in the active list.
#[sqlx::test]
async fn active_list_returns_at_most_500_newest(pool: PgPool) {
    seed(&pool, 500, "t").await;
    assert_eq!(
        list(&pool, View::All, "UTC", None)
            .await
            .unwrap()
            .active
            .len(),
        500
    );
    sqlx::query(
        "INSERT INTO tasks (title, created_at) VALUES ('oldest', now() - interval '2 days')",
    )
    .execute(&pool)
    .await
    .unwrap();
    // A completed row must not take a place in the active list either.
    seed_completed(&pool, 3, "done").await;
    let l = list(&pool, View::All, "UTC", None).await.unwrap();
    assert_eq!(l.active.len(), 500);
    assert!(l.active.iter().all(|t| t.title != "oldest"));
    assert!(l.active.iter().all(|t| !t.title.starts_with("done")));
    assert_eq!(l.active[0].title, "t 1");
}

/// TK003 / views.md: the completed area has at most 500 rows, most recently
/// completed first.
#[sqlx::test]
async fn completed_area_returns_at_most_500_most_recent(pool: PgPool) {
    sqlx::query(
        "INSERT INTO tasks (title, completed_at)
         SELECT 'c ' || g, $1::timestamptz + g * interval '1 second'
           FROM generate_series(1, 501) g",
    )
    .bind("2026-11-08 00:30:00+00")
    .execute(&pool)
    .await
    .unwrap();
    let l = at_now(&pool, View::All).await;
    assert_eq!(l.completed.len(), LIST_LIMIT);
    assert_eq!(l.completed[0].title, "c 501");
    assert!(l.completed.iter().all(|t| t.title != "c 1"));
}

/// TK003: the completed area is ordered by completion time, newest first.
#[sqlx::test]
async fn completed_area_is_ordered_by_completion_time(pool: PgPool) {
    for (title, ts) in [
        ("early", "2026-11-08 01:00+00"),
        ("late", "2026-11-08 11:00+00"),
        ("mid", "2026-11-08 06:00+00"),
    ] {
        let (id, _) = add(&pool, title, None, None).await;
        complete_at(&pool, id, ts).await;
    }
    let l = at_now(&pool, View::All).await;
    assert_eq!(titles_in_order(&l.completed), ["late", "mid", "early"]);
}

/// TK002 view model: dates come out as `YYYY-MM-DD` or none, and the handle is a
/// UUID (not the database id).
#[sqlx::test]
async fn view_model_has_handle_title_and_formatted_dates(pool: PgPool) {
    let (id, h) = add(&pool, "dated", Some(D5), Some(D1)).await;
    add(&pool, "plain", None, None).await;
    let l = at_now(&pool, View::All).await;
    let dated = l.active.iter().find(|t| t.title == "dated").unwrap();
    assert_eq!(dated.id, h);
    assert_ne!(dated.id, id.to_string());
    assert_eq!(dated.due_date.as_deref(), Some(D5));
    assert_eq!(dated.start_date.as_deref(), Some(D1));
    let plain = l.active.iter().find(|t| t.title == "plain").unwrap();
    assert_eq!((&plain.due_date, &plain.start_date), (&None, &None));
}

/// TK002-A4: with 1000 rows the list is fast, and the planner can use the
/// `(created_at, id)` index (sequential scans are off so the choice does
/// not depend on table statistics).
#[sqlx::test]
async fn list_is_fast_and_uses_the_index(pool: PgPool) {
    seed(&pool, 500, "t").await;
    seed(&pool, 500, "u").await;
    let started = std::time::Instant::now();
    list(&pool, View::All, "UTC", None).await.unwrap();
    assert!(started.elapsed() < std::time::Duration::from_secs(1));

    let mut conn = pool.acquire().await.unwrap();
    sqlx::query("ANALYZE tasks")
        .execute(&mut *conn)
        .await
        .unwrap();
    sqlx::query("SET enable_seqscan = off")
        .execute(&mut *conn)
        .await
        .unwrap();
    let plan: Vec<(String,)> = sqlx::query_as(
        "EXPLAIN SELECT title, created_at FROM tasks WHERE completed_at IS NULL
          ORDER BY created_at DESC, id DESC LIMIT 500",
    )
    .fetch_all(&mut *conn)
    .await
    .unwrap();
    let plan = plan.into_iter().map(|r| r.0).collect::<Vec<_>>().join("\n");
    assert!(plan.contains("tasks_created_idx"), "{plan}");
    assert!(!plan.contains("Sort"), "index gives the order: {plan}");
}

// ------------------------------------------------------------ VL001 the views

/// VL001 Today: tasks due D-3, D-1 and D are active; due D+1, no due date and a
/// completed task due D-1 are not.
#[sqlx::test]
async fn today_shows_due_today_or_earlier(pool: PgPool) {
    for (t, due) in [
        ("d-3", Some(D_3)),
        ("d-1", Some(D_1)),
        ("d", Some(D)),
        ("d+1", Some(D1)),
        ("none", None),
    ] {
        add(&pool, t, due, None).await;
    }
    let (id, _) = add(&pool, "done d-1", Some(D_1), None).await;
    complete_at(&pool, id, TODAY_AM).await;
    let l = at_now(&pool, View::Today).await;
    assert_eq!(sorted_titles(&l.active), ["d", "d-1", "d-3"]);
    assert_eq!(l.today, D);
}

/// VL001 Tomorrow: only tasks due D+1 (not completed); D and D+2 are not.
#[sqlx::test]
async fn tomorrow_shows_only_tasks_due_tomorrow(pool: PgPool) {
    for (t, due) in [("d", D), ("d+1", D1), ("d+2", D2), ("d-1", D_1)] {
        add(&pool, t, Some(due), None).await;
    }
    add(&pool, "none", None, None).await;
    let (id, _) = add(&pool, "done d+1", Some(D1), None).await;
    complete_at(&pool, id, TODAY_AM).await;
    let l = at_now(&pool, View::Tomorrow).await;
    assert_eq!(sorted_titles(&l.active), ["d+1"]);
}

/// VL001 All: every active task, with and without dates, past, today, and with a
/// start date after D.
#[sqlx::test]
async fn all_shows_every_active_task(pool: PgPool) {
    add(&pool, "none", None, None).await;
    add(&pool, "past", Some(D_3), None).await;
    add(&pool, "today", Some(D), None).await;
    add(&pool, "future", Some(D5), Some(D2)).await;
    add(&pool, "start only", None, Some(D5)).await;
    let (id, _) = add(&pool, "done", Some(D), None).await;
    complete_at(&pool, id, TODAY_AM).await;
    let l = at_now(&pool, View::All).await;
    assert_eq!(
        sorted_titles(&l.active),
        ["future", "none", "past", "start only", "today"]
    );
}

/// VL001 start date: start D+5 with no due date is in All only; start D+1 with
/// due D+1 is in Tomorrow, not Today.
#[sqlx::test]
async fn start_date_rules(pool: PgPool) {
    add(&pool, "start only", None, Some(D5)).await;
    add(&pool, "starts tomorrow", Some(D1), Some(D1)).await;
    add(&pool, "started", Some(D1), Some(D)).await;
    let today = at_now(&pool, View::Today).await;
    let tomorrow = at_now(&pool, View::Tomorrow).await;
    let all = at_now(&pool, View::All).await;
    assert!(today.active.is_empty());
    assert_eq!(
        sorted_titles(&tomorrow.active),
        ["started", "starts tomorrow"]
    );
    assert_eq!(all.active.len(), 3);
}

/// VL001 completed area: due D-1 done now is in Today and All, not Tomorrow; due
/// D+1 in Tomorrow and All, not Today; no due date only in All; completed
/// yesterday in none; a future start date is ignored (due rule only).
#[sqlx::test]
async fn completed_area_follows_the_due_date_rule(pool: PgPool) {
    for (title, due, start, ts) in [
        ("due d-1", Some(D_1), None, TODAY_AM),
        ("due d+1", Some(D1), None, TODAY_AM),
        ("no due", None, None, TODAY_AM),
        ("yesterday", Some(D), None, YESTERDAY),
        ("future start", Some(D5), Some(D2), TODAY_AM),
        ("due d", Some(D), None, TODAY_AM),
    ] {
        let (id, _) = add(&pool, title, due, start).await;
        complete_at(&pool, id, ts).await;
    }
    let today = at_now(&pool, View::Today).await;
    let tomorrow = at_now(&pool, View::Tomorrow).await;
    let all = at_now(&pool, View::All).await;
    assert_eq!(sorted_titles(&today.completed), ["due d", "due d-1"]);
    assert_eq!(sorted_titles(&tomorrow.completed), ["due d+1"]);
    assert_eq!(
        sorted_titles(&all.completed),
        ["due d", "due d+1", "due d-1", "future start", "no due"]
    );
    for l in [&today, &tomorrow, &all] {
        assert!(l.active.is_empty());
        assert!(l.completed.iter().all(|t| t.title != "yesterday"));
    }
}

// ------------------------------------------------------------------ zones

/// VL001 zone: the same instant is a different day in different zones, and a
/// task due on the zone's local today is in Today for that zone only.
#[sqlx::test]
async fn zone_decides_today(pool: PgPool) {
    // 2026-06-15 12:00 UTC is 2026-06-16 00:00 in Auckland (+12), 2026-06-15 05:00
    // in Los Angeles (-7).
    let now = at(&pool, "2026-06-15 12:00:00+00").await;
    add(&pool, "due 16", Some("2026-06-16"), None).await;
    add(&pool, "due 15", Some("2026-06-15"), None).await;
    let nz = list(&pool, View::Today, "Pacific/Auckland", Some(now))
        .await
        .unwrap();
    let la = list(&pool, View::Today, "America/Los_Angeles", Some(now))
        .await
        .unwrap();
    let utc = list(&pool, View::Today, "UTC", Some(now)).await.unwrap();
    assert_eq!(nz.today, "2026-06-16");
    assert_eq!(la.today, "2026-06-15");
    assert_eq!(utc.today, "2026-06-15");
    assert_eq!(sorted_titles(&nz.active), ["due 15", "due 16"]);
    assert_eq!(sorted_titles(&la.active), ["due 15"]);
    // Tomorrow in Los Angeles is the 16th.
    let la_tomorrow = list(&pool, View::Tomorrow, "America/Los_Angeles", Some(now))
        .await
        .unwrap();
    assert_eq!(sorted_titles(&la_tomorrow.active), ["due 16"]);
}

/// VL001 zone: "completed today" is decided in the user's zone, near midnight.
#[sqlx::test]
async fn completed_today_is_decided_by_the_zone(pool: PgPool) {
    let (id, _) = add(&pool, "x", None, None).await;
    // Completed 2026-06-15 23:30 UTC: still the 15th in UTC, already the 16th in
    // Auckland, the 15th in Los Angeles.
    complete_at(&pool, id, "2026-06-15 23:30+00").await;
    let now = at(&pool, "2026-06-16 00:30:00+00").await;
    // At that "now": UTC is the 16th (completion was yesterday), Auckland the
    // 16th (completion the same local day, 11:30 vs 12:30), LA the 15th (same day).
    let utc = list(&pool, View::All, "UTC", Some(now)).await.unwrap();
    let nz = list(&pool, View::All, "Pacific/Auckland", Some(now))
        .await
        .unwrap();
    let la = list(&pool, View::All, "America/Los_Angeles", Some(now))
        .await
        .unwrap();
    assert_eq!((utc.today.as_str(), utc.completed.len()), ("2026-06-16", 0));
    assert_eq!((nz.today.as_str(), nz.completed.len()), ("2026-06-16", 1));
    assert_eq!((la.today.as_str(), la.completed.len()), ("2026-06-15", 1));
}

/// VL001-A3: hostile or missing time zone values resolve to UTC without error;
/// valid ones (also distant ones) are kept; the day shifts only for valid zones.
#[sqlx::test]
async fn hostile_zones_fall_back_to_utc(pool: PgPool) {
    let long = "A".repeat(4096);
    for candidate in [
        None,
        Some(""),
        Some("Europe/Nowhere"),
        Some(long.as_str()),
        Some("'; DROP TABLE tasks;--"),
        Some("EST5EDT,M3.2.0,M11.1.0"),
        Some("+99:00"),
        Some("pacific/auckland"),
        Some("europe/stockholm"),
        Some("UTC\0"),
    ] {
        let zone = timezone::resolve(&pool, candidate).await;
        assert_eq!(zone, "UTC", "{:?}", candidate.map(str::len));
        let l = list(&pool, View::Today, &zone, Some(NOW)).await.unwrap();
        assert_eq!(l.today, D);
    }
    for good in [
        "Pacific/Auckland",
        "Pacific/Kiritimati",
        "Etc/GMT+12",
        "Europe/Stockholm",
        "UTC",
    ] {
        assert_eq!(timezone::resolve(&pool, Some(good)).await, good);
    }
    // Distant zones shift the day: Kiritimati is UTC+14, Etc/GMT+12 is UTC-12.
    let ahead = list(
        &pool,
        View::Today,
        "Pacific/Kiritimati",
        Some(NOW + 11 * 3600),
    )
    .await
    .unwrap();
    let behind = list(&pool, View::Today, "Etc/GMT+12", Some(NOW - 13 * 3600))
        .await
        .unwrap();
    assert_eq!(ahead.today, "2026-11-09");
    assert_eq!(behind.today, "2026-11-07");
    // The table is intact.
    assert_eq!(super::count(&pool).await, 0);
}

/// VL001 boundary: DST change days and the leap day compute today and tomorrow
/// without error.
#[sqlx::test]
async fn dst_change_days_and_leap_day_work(pool: PgPool) {
    add(&pool, "leap", Some("2028-02-29"), None).await;
    add(&pool, "march first", Some("2028-03-01"), None).await;
    for (zone, local_noon, today, tomorrow) in [
        // US spring forward and fall back, EU spring forward and fall back.
        (
            "America/New_York",
            "2026-03-08 12:00",
            "2026-03-08",
            "2026-03-09",
        ),
        (
            "America/New_York",
            "2026-11-01 12:00",
            "2026-11-01",
            "2026-11-02",
        ),
        (
            "Europe/Stockholm",
            "2026-03-29 12:00",
            "2026-03-29",
            "2026-03-30",
        ),
        (
            "Europe/Stockholm",
            "2026-10-25 12:00",
            "2026-10-25",
            "2026-10-26",
        ),
        (
            "Europe/Stockholm",
            "2028-02-28 12:00",
            "2028-02-28",
            "2028-02-29",
        ),
        (
            "Europe/Stockholm",
            "2028-02-29 12:00",
            "2028-02-29",
            "2028-03-01",
        ),
        (
            "Pacific/Auckland",
            "2026-09-27 12:00",
            "2026-09-27",
            "2026-09-28",
        ),
    ] {
        let now: i64 = sqlx::query_scalar(
            "SELECT extract(epoch FROM ($1::timestamp AT TIME ZONE $2::text))::bigint",
        )
        .bind(local_noon)
        .bind(zone)
        .fetch_one(&pool)
        .await
        .unwrap();
        let t = list(&pool, View::Today, zone, Some(now)).await.unwrap();
        assert_eq!(t.today, today, "{zone} {local_noon}");
        let tm = list(&pool, View::Tomorrow, zone, Some(now)).await.unwrap();
        assert_eq!(tm.today, today);
        if tomorrow == "2028-02-29" {
            assert_eq!(sorted_titles(&tm.active), ["leap"]);
        }
        if tomorrow == "2028-03-01" {
            assert_eq!(sorted_titles(&tm.active), ["march first"]);
        }
    }
}

/// TK001-A10: tasks at both ends of the date range do not break any view (no
/// overflow, no error), including `due + 1 day` at 2100-12-31.
#[sqlx::test]
async fn range_end_dates_do_not_break_the_list(pool: PgPool) {
    add(&pool, "min", Some("2000-01-01"), Some("2000-01-01")).await;
    add(&pool, "max", Some("2100-12-31"), Some("2100-12-31")).await;
    let (id, _) = add(&pool, "max done", Some("2100-12-31"), None).await;
    complete_at(&pool, id, TODAY_AM).await;
    for view in View::DEFAULTS {
        let l = at_now(&pool, view.clone()).await;
        if view == View::Today {
            assert_eq!(sorted_titles(&l.active), ["min"]);
        }
        if view == View::All {
            assert_eq!(sorted_titles(&l.active), ["max", "min"]);
        }
    }
    // And with "today" at the last day of the range.
    let last = at(&pool, "2100-12-31 12:00+00").await;
    for view in View::DEFAULTS {
        list(&pool, view.clone(), "UTC", Some(last)).await.unwrap();
    }
    let l = list(&pool, View::Today, "UTC", Some(last)).await.unwrap();
    assert_eq!(sorted_titles(&l.active), ["max", "min"]);
}

/// VL001: `today` in the response equals the date in the user's zone when the
/// database clock is used (`now` is `None`).
#[sqlx::test]
async fn today_follows_the_database_clock_in_the_zone(pool: PgPool) {
    for zone in ["UTC", "Pacific/Kiritimati", "Etc/GMT+12"] {
        let want: String =
            sqlx::query_scalar("SELECT to_char((now() AT TIME ZONE $1)::date, 'YYYY-MM-DD')")
                .bind(zone)
                .fetch_one(&pool)
                .await
                .unwrap();
        let l = list(&pool, View::All, zone, None).await.unwrap();
        assert_eq!(l.today, want, "{zone}");
    }
}
