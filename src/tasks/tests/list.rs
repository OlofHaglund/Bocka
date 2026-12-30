//! Tests for listing tasks (TK002) and the views (VL001). Dates are relative to D = today in
//! the zone used; with [`NOW`] (2026-11-08 12:00 UTC) and zone `UTC` that is
//! D = 2026-11-08.

use super::{
    LIST_LIMIT, NOW, add, app::list, at, complete_at, create, seed, seed_completed, sorted_titles,
    titles_in_order,
};
use crate::auth::tests::data::{add_many, date_in, edit_task, time};
use crate::clock::{DAY, SECOND};
use crate::tasks::book::records::Task;
use crate::{
    storage::file::Storage,
    tasks::{api::TaskList, book::zone::Zone, views::View},
};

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
async fn at_now(storage: &Storage, view: View) -> TaskList {
    list(storage, view, "UTC", Some(NOW)).await.unwrap()
}

// -------------------------------------------------------------- TK002 basics

/// TK002: with three stored tasks the list contains exactly those three,
/// in every view that has no date rule.
#[tokio::test]
async fn list_contains_exactly_the_tasks_there_are() {
    let storage = Storage::in_memory();
    for t in ["t1", "t2", "t3"] {
        create(&storage, t, "", "", None).await.unwrap();
    }
    let all = list(&storage, View::All, "UTC", None).await.unwrap();
    assert_eq!(sorted_titles(&all.active), ["t1", "t2", "t3"]);
    assert!(all.completed.is_empty());
}

/// TK002: an instance without tasks gets empty lists in every default view (not an
/// error), and still gets today's date.
#[tokio::test]
async fn list_of_an_empty_instance_is_empty() {
    let storage = Storage::in_memory();
    for view in View::DEFAULTS {
        let l = at_now(&storage, view.clone()).await;
        assert!(l.active.is_empty() && l.completed.is_empty());
        assert_eq!(l.today, D);
        assert!(l.views.is_empty() && l.tags.is_empty());
    }
}

/// TK002 user story: newest first.
#[tokio::test]
async fn list_is_newest_first() {
    let storage = Storage::in_memory();
    seed(&storage, 3, "t").await; // "t 1" is the newest, "t 3" the oldest
    let l = list(&storage, View::All, "UTC", None).await.unwrap();
    assert_eq!(titles_in_order(&l.active), ["t 1", "t 2", "t 3"]);
}

/// TK002 user story: tasks of the same `created_at` always come in the same order, by
/// handle.
#[tokio::test]
async fn equal_timestamps_have_a_stable_order() {
    let storage = Storage::in_memory();
    let at = time("2026-01-01 12:00:00Z");
    for t in ["first", "second", "third"] {
        let id = add(&storage, t, None, None).await;
        edit_task(&storage, &id, move |task| task.created_at = at).await;
    }
    let l = list(&storage, View::All, "UTC", None).await.unwrap();
    for _ in 0..3 {
        let again = list(&storage, View::All, "UTC", None).await.unwrap();
        assert_eq!(again.active, l.active);
    }
    let mut handles: Vec<&String> = l.active.iter().map(|t| &t.id).collect();
    assert_eq!(handles.len(), 3);
    assert!(handles.is_sorted());
    handles.dedup();
    assert_eq!(handles.len(), 3);
}

/// TK002-A4: 500 active tasks are all returned; with 501 rows only the newest
/// 500; completed tasks are not in the active list.
#[tokio::test]
async fn active_list_returns_at_most_500_newest() {
    let storage = Storage::in_memory();
    seed(&storage, 500, "t").await;
    assert_eq!(
        list(&storage, View::All, "UTC", None)
            .await
            .unwrap()
            .active
            .len(),
        500
    );
    let oldest = add(&storage, "oldest", None, None).await;
    edit_task(&storage, &oldest, |task| task.created_at -= 2 * DAY).await;
    // A completed row must not take a place in the active list either.
    seed_completed(&storage, 3, "done").await;
    let l = list(&storage, View::All, "UTC", None).await.unwrap();
    assert_eq!(l.active.len(), 500);
    assert!(l.active.iter().all(|t| t.title != "oldest"));
    assert!(l.active.iter().all(|t| !t.title.starts_with("done")));
    assert_eq!(l.active[0].title, "t 1");
}

/// TK003 / views.md: the completed area has at most 500 rows, most recently
/// completed first.
#[tokio::test]
async fn completed_area_returns_at_most_500_most_recent() {
    let storage = Storage::in_memory();
    let make = |i| Task {
        title: format!("c {i}"),
        completed_at: Some(time("2026-11-08 00:30:00Z") + i * SECOND),
        ..Task::default()
    };
    add_many(&storage, 501, make).await;
    let l = at_now(&storage, View::All).await;
    assert_eq!(l.completed.len(), LIST_LIMIT);
    assert_eq!(l.completed[0].title, "c 501");
    assert!(l.completed.iter().all(|t| t.title != "c 1"));
}

/// TK003: the completed area is ordered by completion time, newest first.
#[tokio::test]
async fn completed_area_is_ordered_by_completion_time() {
    let storage = Storage::in_memory();
    for (title, ts) in [
        ("early", "2026-11-08 01:00+00"),
        ("late", "2026-11-08 11:00+00"),
        ("mid", "2026-11-08 06:00+00"),
    ] {
        let id = add(&storage, title, None, None).await;
        complete_at(&storage, id, ts).await;
    }
    let l = at_now(&storage, View::All).await;
    assert_eq!(titles_in_order(&l.completed), ["late", "mid", "early"]);
}

/// TK002 view model: dates come out as `YYYY-MM-DD` or none, and the handle is a
/// UUID.
#[tokio::test]
async fn view_model_has_handle_title_and_formatted_dates() {
    let storage = Storage::in_memory();
    let h = add(&storage, "dated", Some(D5), Some(D1)).await;
    add(&storage, "plain", None, None).await;
    let l = at_now(&storage, View::All).await;
    let dated = l.active.iter().find(|t| t.title == "dated").unwrap();
    assert_eq!(dated.id, h);
    assert_eq!(dated.due_date.as_deref(), Some(D5));
    assert_eq!(dated.start_date.as_deref(), Some(D1));
    let plain = l.active.iter().find(|t| t.title == "plain").unwrap();
    assert_eq!((&plain.due_date, &plain.start_date), (&None, &None));
}

/// TK002-A4: with 1000 rows the list is fast.
#[tokio::test]
async fn list_is_fast_with_1000_tasks() {
    let storage = Storage::in_memory();
    seed(&storage, 500, "t").await;
    seed(&storage, 500, "u").await;
    let started = std::time::Instant::now();
    list(&storage, View::All, "UTC", None).await.unwrap();
    assert!(started.elapsed() < std::time::Duration::from_secs(1));
}

// ------------------------------------------------------------ VL001 the views

/// VL001 Today: tasks due D-3, D-1 and D are active; due D+1, no due date and a
/// completed task due D-1 are not.
#[tokio::test]
async fn today_shows_due_today_or_earlier() {
    let storage = Storage::in_memory();
    for (t, due) in [
        ("d-3", Some(D_3)),
        ("d-1", Some(D_1)),
        ("d", Some(D)),
        ("d+1", Some(D1)),
        ("none", None),
    ] {
        add(&storage, t, due, None).await;
    }
    let id = add(&storage, "done d-1", Some(D_1), None).await;
    complete_at(&storage, id, TODAY_AM).await;
    let l = at_now(&storage, View::Today).await;
    assert_eq!(sorted_titles(&l.active), ["d", "d-1", "d-3"]);
    assert_eq!(l.today, D);
}

/// VL001 Tomorrow: only tasks due D+1 (not completed); D and D+2 are not.
#[tokio::test]
async fn tomorrow_shows_only_tasks_due_tomorrow() {
    let storage = Storage::in_memory();
    for (t, due) in [("d", D), ("d+1", D1), ("d+2", D2), ("d-1", D_1)] {
        add(&storage, t, Some(due), None).await;
    }
    add(&storage, "none", None, None).await;
    let id = add(&storage, "done d+1", Some(D1), None).await;
    complete_at(&storage, id, TODAY_AM).await;
    let l = at_now(&storage, View::Tomorrow).await;
    assert_eq!(sorted_titles(&l.active), ["d+1"]);
}

/// VL001 All: every active task, with and without dates, past, today, and with a
/// start date after D.
#[tokio::test]
async fn all_shows_every_active_task() {
    let storage = Storage::in_memory();
    add(&storage, "none", None, None).await;
    add(&storage, "past", Some(D_3), None).await;
    add(&storage, "today", Some(D), None).await;
    add(&storage, "future", Some(D5), Some(D2)).await;
    add(&storage, "start only", None, Some(D5)).await;
    let id = add(&storage, "done", Some(D), None).await;
    complete_at(&storage, id, TODAY_AM).await;
    let l = at_now(&storage, View::All).await;
    assert_eq!(
        sorted_titles(&l.active),
        ["future", "none", "past", "start only", "today"]
    );
}

/// VL001 start date: start D+5 with no due date is in All only; start D+1 with
/// due D+1 is in Tomorrow, not Today.
#[tokio::test]
async fn start_date_rules() {
    let storage = Storage::in_memory();
    add(&storage, "start only", None, Some(D5)).await;
    add(&storage, "starts tomorrow", Some(D1), Some(D1)).await;
    add(&storage, "started", Some(D1), Some(D)).await;
    let today = at_now(&storage, View::Today).await;
    let tomorrow = at_now(&storage, View::Tomorrow).await;
    let all = at_now(&storage, View::All).await;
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
#[tokio::test]
async fn completed_area_follows_the_due_date_rule() {
    let storage = Storage::in_memory();
    for (title, due, start, ts) in [
        ("due d-1", Some(D_1), None, TODAY_AM),
        ("due d+1", Some(D1), None, TODAY_AM),
        ("no due", None, None, TODAY_AM),
        ("yesterday", Some(D), None, YESTERDAY),
        ("future start", Some(D5), Some(D2), TODAY_AM),
        ("due d", Some(D), None, TODAY_AM),
    ] {
        let id = add(&storage, title, due, start).await;
        complete_at(&storage, id, ts).await;
    }
    let today = at_now(&storage, View::Today).await;
    let tomorrow = at_now(&storage, View::Tomorrow).await;
    let all = at_now(&storage, View::All).await;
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
#[tokio::test]
async fn zone_decides_today() {
    let storage = Storage::in_memory();
    // 2026-06-15 12:00 UTC is 2026-06-16 00:00 in Auckland (+12), 2026-06-15 05:00
    // in Los Angeles (-7).
    let now = at("2026-06-15 12:00:00+00");
    add(&storage, "due 16", Some("2026-06-16"), None).await;
    add(&storage, "due 15", Some("2026-06-15"), None).await;
    let nz = list(&storage, View::Today, "Pacific/Auckland", Some(now))
        .await
        .unwrap();
    let la = list(&storage, View::Today, "America/Los_Angeles", Some(now))
        .await
        .unwrap();
    let utc = list(&storage, View::Today, "UTC", Some(now)).await.unwrap();
    assert_eq!(nz.today, "2026-06-16");
    assert_eq!(la.today, "2026-06-15");
    assert_eq!(utc.today, "2026-06-15");
    assert_eq!(sorted_titles(&nz.active), ["due 15", "due 16"]);
    assert_eq!(sorted_titles(&la.active), ["due 15"]);
    // Tomorrow in Los Angeles is the 16th.
    let la_tomorrow = list(&storage, View::Tomorrow, "America/Los_Angeles", Some(now))
        .await
        .unwrap();
    assert_eq!(sorted_titles(&la_tomorrow.active), ["due 16"]);
}

/// VL001 zone: "completed today" is decided in the user's zone, near midnight.
#[tokio::test]
async fn completed_today_is_decided_by_the_zone() {
    let storage = Storage::in_memory();
    let id = add(&storage, "x", None, None).await;
    // Completed 2026-06-15 23:30 UTC: still the 15th in UTC, already the 16th in
    // Auckland, the 15th in Los Angeles.
    complete_at(&storage, id, "2026-06-15 23:30+00").await;
    let now = at("2026-06-16 00:30:00+00");
    // At that "now": UTC is the 16th (completion was yesterday), Auckland the
    // 16th (completion the same local day, 11:30 vs 12:30), LA the 15th (same day).
    let utc = list(&storage, View::All, "UTC", Some(now)).await.unwrap();
    let nz = list(&storage, View::All, "Pacific/Auckland", Some(now))
        .await
        .unwrap();
    let la = list(&storage, View::All, "America/Los_Angeles", Some(now))
        .await
        .unwrap();
    assert_eq!((utc.today.as_str(), utc.completed.len()), ("2026-06-16", 0));
    assert_eq!((nz.today.as_str(), nz.completed.len()), ("2026-06-16", 1));
    assert_eq!((la.today.as_str(), la.completed.len()), ("2026-06-15", 1));
}

/// VL001-A3: hostile or missing time zone values resolve to UTC without error;
/// valid ones (also distant ones) are kept; the day shifts only for valid zones.
#[tokio::test]
async fn hostile_zones_fall_back_to_utc() {
    let storage = Storage::in_memory();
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
        let zone = Zone::or_utc(candidate).name().to_owned();
        assert_eq!(zone, "UTC", "{:?}", candidate.map(str::len));
        let l = list(&storage, View::Today, &zone, Some(NOW)).await.unwrap();
        assert_eq!(l.today, D);
    }
    for good in [
        "Pacific/Auckland",
        "Pacific/Kiritimati",
        "Etc/GMT+12",
        "Europe/Stockholm",
        "UTC",
    ] {
        assert_eq!(Zone::or_utc(Some(good)).name(), good);
    }
    // Distant zones shift the day: Kiritimati is UTC+14, Etc/GMT+12 is UTC-12.
    let ahead = list(
        &storage,
        View::Today,
        "Pacific/Kiritimati",
        Some(NOW + 11 * 3600),
    )
    .await
    .unwrap();
    let behind = list(&storage, View::Today, "Etc/GMT+12", Some(NOW - 13 * 3600))
        .await
        .unwrap();
    assert_eq!(ahead.today, "2026-11-09");
    assert_eq!(behind.today, "2026-11-07");
    // The table is intact.
    assert_eq!(super::count(&storage).await, 0);
}

/// VL001 boundary: DST change days and the leap day compute today and tomorrow
/// without error.
#[tokio::test]
async fn dst_change_days_and_leap_day_work() {
    let storage = Storage::in_memory();
    add(&storage, "leap", Some("2028-02-29"), None).await;
    add(&storage, "march first", Some("2028-03-01"), None).await;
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
        let noon: jiff::civil::DateTime = local_noon.replace(' ', "T").parse().unwrap();
        let rules = jiff::tz::TimeZoneDatabase::bundled().get(zone).unwrap();
        let now = rules.to_timestamp(noon).unwrap().as_second();
        let t = list(&storage, View::Today, zone, Some(now)).await.unwrap();
        assert_eq!(t.today, today, "{zone} {local_noon}");
        let tm = list(&storage, View::Tomorrow, zone, Some(now))
            .await
            .unwrap();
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
#[tokio::test]
async fn range_end_dates_do_not_break_the_list() {
    let storage = Storage::in_memory();
    add(&storage, "min", Some("2000-01-01"), Some("2000-01-01")).await;
    add(&storage, "max", Some("2100-12-31"), Some("2100-12-31")).await;
    let id = add(&storage, "max done", Some("2100-12-31"), None).await;
    complete_at(&storage, id, TODAY_AM).await;
    for view in View::DEFAULTS {
        let l = at_now(&storage, view.clone()).await;
        if view == View::Today {
            assert_eq!(sorted_titles(&l.active), ["min"]);
        }
        if view == View::All {
            assert_eq!(sorted_titles(&l.active), ["max", "min"]);
        }
    }
    // And with "today" at the last day of the range.
    let last = at("2100-12-31 12:00+00");
    for view in View::DEFAULTS {
        list(&storage, view.clone(), "UTC", Some(last))
            .await
            .unwrap();
    }
    let l = list(&storage, View::Today, "UTC", Some(last))
        .await
        .unwrap();
    assert_eq!(sorted_titles(&l.active), ["max", "min"]);
}

/// VL001: `today` in the response equals the date in the user's zone when the
/// clock is used (`now` is `None`).
#[tokio::test]
async fn today_follows_the_clock_in_the_zone() {
    let storage = Storage::in_memory();
    for zone in ["UTC", "Pacific/Kiritimati", "Etc/GMT+12"] {
        let want = date_in(zone, 0);
        let l = list(&storage, View::All, zone, None).await.unwrap();
        assert_eq!(l.today, want, "{zone}");
    }
}
