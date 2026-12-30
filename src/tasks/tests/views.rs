//! Tests for custom views (VL002). HTTP-level checks (session, Origin, status
//! codes, redirects, headers, rendering) are in `http/views.rs`. Expected values
//! are the semantics of `design/views.md` ("Custom views") and the checks in
//! `user-stories/VL002-Create-View.md`. Dates are relative to D = 2026-11-08
//! (`now` = [`NOW`], zone `UTC`) unless a test says otherwise.

use super::{
    NOW, UNKNOWN, add,
    app::{add_task_tag, create, create_view, list, remove_task_tag},
    at, bounded, complete_at, insert_tag, sorted_titles, tag_handle, titles_in_order,
};
use crate::auth::tests::data::{edit_task, link, look, remove_rows, seed, seed_views, tag_names};
use crate::clock::DAY;
use crate::tasks::tags::name_key;
use crate::{
    storage::file::Storage,
    tasks::{custom_views::ViewForm, error::TaskError, views::View},
};
use std::collections::BTreeSet;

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
pub(super) async fn mk(storage: &Storage, form: &ViewForm<'_>) -> String {
    let existing = look(storage, |book| book.views.len()).await as i64;
    let now = NOW - 100_000 + 61 * existing;
    create_view(storage, form, Some(now)).await.unwrap().id
}

/// Adds a task with dates and the given tags (display names).
pub(super) async fn task(
    storage: &Storage,
    title: &str,
    due: Option<&str>,
    start: Option<&str>,
    tags: &[&str],
) -> String {
    let h = add(storage, title, due, start).await;
    for tag in tags {
        add_task_tag(storage, &h, tag, Some(NOW - 100_000))
            .await
            .unwrap();
    }
    h
}

/// The sorted titles of the active and completed lists of a custom view at `now` in
/// `zone`.
async fn shows(
    storage: &Storage,
    handle: &str,
    zone: &str,
    now: i64,
) -> (Vec<String>, Vec<String>) {
    let l = list(storage, View::Custom(handle.to_owned()), zone, Some(now))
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
pub(super) async fn active(storage: &Storage, handle: &str) -> Vec<String> {
    shows(storage, handle, "UTC", NOW).await.0
}

/// Number of views, and of their tags.
async fn view_rows(storage: &Storage) -> (usize, usize) {
    look(storage, |book| {
        let tags = book.views.iter().map(|(_, view)| view.tags.len()).sum();
        (book.views.len(), tags)
    })
    .await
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
#[tokio::test]
async fn match_all_needs_every_condition() {
    let storage = Storage::in_memory();
    task(&storage, "AB", Some(D), Some(D_1), &["A", "B"]).await;
    task(&storage, "A only", Some(D1), None, &["A"]).await;
    task(&storage, "B only", None, None, &["B"]).await;
    task(&storage, "plain due D", Some(D), None, &[]).await;
    let (ta, tb) = (
        tag_handle(&storage, "A").await,
        tag_handle(&storage, "B").await,
    );
    let both = format!("{ta} {tb}");

    let v = mk(
        &storage,
        &ViewForm {
            tags: &both,
            ..base("tags A and B")
        },
    )
    .await;
    assert_eq!(active(&storage, &v).await, ["AB"]);
    let v = mk(
        &storage,
        &ViewForm {
            tags: &both,
            due_from: D,
            due_to: D,
            ..base("A B due D")
        },
    )
    .await;
    assert_eq!(active(&storage, &v).await, ["AB"]);
    // The task starts D-1, so a start range of exactly D no longer matches it.
    let v = mk(
        &storage,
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
    assert!(active(&storage, &v).await.is_empty());
    let v = mk(
        &storage,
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
    assert_eq!(active(&storage, &v).await, ["AB"]);
    // One tag and a date: both must hold.
    let v = mk(
        &storage,
        &ViewForm {
            tags: &ta,
            due_from: D,
            due_to: D,
            ..base("A due D")
        },
    )
    .await;
    assert_eq!(active(&storage, &v).await, ["AB"]);
    // The match-all view of the date only has no tag condition.
    let v = mk(
        &storage,
        &ViewForm {
            due_from: D,
            due_to: D,
            ..base("due D")
        },
    )
    .await;
    assert_eq!(active(&storage, &v).await, ["AB", "plain due D"]);
}

/// VL002 semantics with `any`: at least one present condition must hold, each tag
/// counts as one condition.
#[tokio::test]
async fn match_any_needs_one_condition() {
    let storage = Storage::in_memory();
    task(&storage, "AB", Some(D), Some(D_1), &["A", "B"]).await;
    task(&storage, "A only", Some(D1), None, &["A"]).await;
    task(&storage, "B only", None, None, &["B"]).await;
    task(&storage, "plain due D", Some(D), None, &[]).await;
    task(&storage, "plain due D+3", Some(D3), None, &[]).await;
    task(&storage, "C only", None, None, &["C"]).await;
    let (ta, tb) = (
        tag_handle(&storage, "A").await,
        tag_handle(&storage, "B").await,
    );
    let both = format!("{ta} {tb}");

    let v = mk(
        &storage,
        &ViewForm {
            match_mode: "any",
            tags: &both,
            ..base("any A B")
        },
    )
    .await;
    assert_eq!(active(&storage, &v).await, ["A only", "AB", "B only"]);
    let v = mk(
        &storage,
        &ViewForm {
            match_mode: "any",
            due_from: D,
            due_to: D,
            ..base("any due D")
        },
    )
    .await;
    assert_eq!(active(&storage, &v).await, ["AB", "plain due D"]);
    let v = mk(
        &storage,
        &ViewForm {
            match_mode: "any",
            tags: &ta,
            due_from: D,
            due_to: D,
            ..base("any A or due D")
        },
    )
    .await;
    assert_eq!(active(&storage, &v).await, ["A only", "AB", "plain due D"]);
    // Dates only: a start range or the window also count as one condition each.
    let v = mk(
        &storage,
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
        active(&storage, &v).await,
        ["A only", "AB", "plain due D", "plain due D+3"]
    );
}

/// VL002: "date into the future" with basis `due` and 7 days matches tasks due D,
/// D+3 and D+7, and not D-1 (overdue), D+8 or a task without a due date; the same
/// for the start date; 365 days works; no condition is added for the other date.
#[tokio::test]
async fn window_is_today_through_today_plus_n() {
    let storage = Storage::in_memory();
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
        task(&storage, title, due, None, &[]).await;
    }
    for (title, start) in [
        ("start-1", D_1),
        ("start0", D),
        ("start3", D3),
        ("start7", D7),
        ("start8", D8),
    ] {
        task(&storage, title, None, Some(start), &[]).await;
    }
    let v = mk(
        &storage,
        &ViewForm {
            window_basis: "due",
            window_days: "7",
            ..base("due 7")
        },
    )
    .await;
    assert_eq!(active(&storage, &v).await, ["due0", "due3", "due7"]);
    let v = mk(
        &storage,
        &ViewForm {
            window_basis: "start",
            window_days: "7",
            ..base("start 7")
        },
    )
    .await;
    assert_eq!(active(&storage, &v).await, ["start0", "start3", "start7"]);
    let v = mk(
        &storage,
        &ViewForm {
            window_basis: "due",
            window_days: "1",
            ..base("due 1")
        },
    )
    .await;
    assert_eq!(active(&storage, &v).await, ["due0"]);
    let v = mk(
        &storage,
        &ViewForm {
            window_basis: "due",
            window_days: "365",
            ..base("due 365")
        },
    )
    .await;
    let got = active(&storage, &v).await;
    assert_eq!(got, ["due0", "due3", "due365", "due7", "due8"]);
}

/// VL002: the window moves with today: the same stored dates give different
/// results in two zones near midnight.
#[tokio::test]
async fn window_moves_with_the_zone() {
    let storage = Storage::in_memory();
    task(&storage, "due D", Some(D), None, &[]).await;
    task(&storage, "due D+1", Some(D1), None, &[]).await;
    task(&storage, "due D+2", Some(D2), None, &[]).await;
    let v = mk(
        &storage,
        &ViewForm {
            window_basis: "due",
            window_days: "1",
            ..base("next day")
        },
    )
    .await;
    // 23:30 UTC on D is 12:30 on D+1 in Auckland (UTC+13 in November).
    let late = at("2026-11-08 23:30+00");
    let (utc, _) = shows(&storage, &v, "UTC", late).await;
    assert_eq!(utc, ["due D", "due D+1"]);
    let (nz, _) = shows(&storage, &v, "Pacific/Auckland", late).await;
    assert_eq!(nz, ["due D+1", "due D+2"]);
    let (la, _) = shows(&storage, &v, "America/Los_Angeles", late).await;
    assert_eq!(la, ["due D", "due D+1"]);
}

/// VL002: the completed-today area uses the view's conditions: a task completed
/// today that meets them is in `completed`, one completed yesterday is in neither,
/// a completed task is not in `active`, and a completed task that does not meet
/// the conditions is not shown.
#[tokio::test]
async fn completed_area_uses_the_conditions() {
    let storage = Storage::in_memory();
    task(&storage, "open", Some(D1), None, &["W"]).await;
    let done_today = task(&storage, "done today", Some(D1), None, &["W"]).await;
    complete_at(&storage, done_today, "2026-11-08 08:00+00").await;
    let done_old = task(&storage, "done yesterday", Some(D1), None, &["W"]).await;
    complete_at(&storage, done_old, "2026-11-07 12:00+00").await;
    let other = task(&storage, "done elsewhere", Some(D8), None, &["W"]).await;
    complete_at(&storage, other, "2026-11-08 08:00+00").await;
    let w = tag_handle(&storage, "W").await;
    let v = mk(
        &storage,
        &ViewForm {
            tags: &w,
            window_basis: "due",
            window_days: "7",
            ..base("window and tag")
        },
    )
    .await;
    let (act, done) = shows(&storage, &v, "UTC", NOW).await;
    assert_eq!(act, ["open"]);
    assert_eq!(done, ["done today"]);
    // With `any` the tag alone is enough: both tagged tasks completed today show.
    let v = mk(
        &storage,
        &ViewForm {
            match_mode: "any",
            tags: &w,
            window_basis: "due",
            window_days: "7",
            ..base("any window or tag")
        },
    )
    .await;
    let (act, done) = shows(&storage, &v, "UTC", NOW).await;
    assert_eq!(act, ["open"]);
    assert_eq!(done, ["done elsewhere", "done today"]);
}

/// VL002: ranges are inclusive at both ends: only `from` means on or after, only
/// `to` on or before, both the same day exactly that day; a task without that
/// date never matches; the same for the start range.
#[tokio::test]
async fn ranges_are_inclusive_and_need_the_date() {
    let storage = Storage::in_memory();
    for (title, date) in [
        ("d-2", D_2),
        ("d-1", D_1),
        ("d0", D),
        ("d+1", D1),
        ("d+2", D2),
    ] {
        task(&storage, title, Some(date), None, &[]).await;
        task(&storage, &format!("s{title}"), None, Some(date), &[]).await;
    }
    task(&storage, "undated", None, None, &[]).await;
    for (due_from, due_to, want) in [
        (D, "", vec!["d+1", "d+2", "d0"]),
        ("", D, vec!["d-1", "d-2", "d0"]),
        (D, D, vec!["d0"]),
        (D_1, D1, vec!["d+1", "d-1", "d0"]),
        (D1, D1, vec!["d+1"]),
        ("2026-11-20", "", vec![]),
    ] {
        let v = mk(
            &storage,
            &ViewForm {
                due_from,
                due_to,
                ..base(&format!("due {due_from}..{due_to}"))
            },
        )
        .await;
        assert_eq!(
            active(&storage, &v).await,
            want,
            "due {due_from:?}..{due_to:?}"
        );
        let v = mk(
            &storage,
            &ViewForm {
                start_from: due_from,
                start_to: due_to,
                ..base(&format!("start {due_from}..{due_to}"))
            },
        )
        .await;
        let want_start: Vec<String> = want.iter().map(|t| format!("s{t}")).collect();
        assert_eq!(
            active(&storage, &v).await,
            want_start,
            "start {due_from:?}..{due_to:?}"
        );
    }
}

/// VL002: a custom view adds no implicit rule: a view with only a tag shows a task
/// with a future start date, an overdue one, and one with no dates.
#[tokio::test]
async fn a_view_has_no_implicit_rules() {
    let storage = Storage::in_memory();
    task(
        &storage,
        "future start",
        Some("2026-12-31"),
        Some("2026-12-01"),
        &["T"],
    )
    .await;
    task(&storage, "overdue", Some("2026-01-01"), None, &["T"]).await;
    task(&storage, "no dates", None, None, &["T"]).await;
    task(&storage, "untagged", None, None, &[]).await;
    let t = tag_handle(&storage, "T").await;
    let v = mk(
        &storage,
        &ViewForm {
            tags: &t,
            ..base("only a tag")
        },
    )
    .await;
    assert_eq!(
        active(&storage, &v).await,
        ["future start", "no dates", "overdue"]
    );
}

/// VL002: `custom:<own handle>` shows the view's tasks, newest first; `list`
/// returns the views (name and handle, oldest first) for the pane in every
/// view; a view with 500 matching tasks returns 500 rows, with 501 only 500.
#[tokio::test]
async fn own_view_lists_its_tasks_and_names_for_the_pane() {
    let storage = Storage::in_memory();
    let h1 = add(&storage, "older", Some(D), None).await;
    add(&storage, "newer", Some(D), None).await;
    edit_task(&storage, &h1, |task| task.created_at -= DAY).await;
    let v1 = mk(
        &storage,
        &ViewForm {
            due_from: D,
            due_to: D,
            ..base("First view")
        },
    )
    .await;
    let v2 = mk(
        &storage,
        &ViewForm {
            due_from: D1,
            ..base("Second view")
        },
    )
    .await;
    let l = list(&storage, View::Custom(v1.clone()), "UTC", Some(NOW))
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
        let l = list(&storage, view, "UTC", Some(NOW)).await.unwrap();
        assert_eq!(l.views.len(), 2);
    }
    // 501 matching tasks: only 500 rows.
    let bulk_handle = insert_tag(&storage, "bulk").await;
    let bulk = seed(&storage, 501, "bulk").await;
    for task in &bulk {
        link(&storage, task, &bulk_handle).await;
    }

    let vb = mk(
        &storage,
        &ViewForm {
            tags: &bulk_handle,
            ..base("Bulk")
        },
    )
    .await;
    let l = list(&storage, View::Custom(vb), "UTC", Some(NOW))
        .await
        .unwrap();
    assert_eq!(l.active.len(), super::LIST_LIMIT);
    assert_eq!(l.active[0].title, "bulk 1", "the newest rows are kept");
}

/// VL002 unknown handle: `custom:<valid UUID that no view has>` gives the same
/// result as `zzz` (Today); numbers, cut handles, braces, other case, a 1 MB value,
/// SQL text and an extra `user_id` argument behave as Today with no error.
#[tokio::test]
async fn unknown_view_handle_is_today_like_zzz() {
    let storage = Storage::in_memory();
    task(&storage, "secret", Some(D), None, &[]).await;
    let view = mk(
        &storage,
        &ViewForm {
            due_from: D1,
            due_to: D1,
            ..base("A-secret-view")
        },
    )
    .await;

    let list_of = |raw: String| {
        let storage = storage.clone();
        async move {
            list(&storage, View::parse(&raw), "UTC", Some(NOW))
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
        format!("custom:{}", &view[1..]),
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
    let direct = list(&storage, View::Custom(UNKNOWN.to_owned()), "UTC", Some(NOW))
        .await
        .unwrap();
    assert_eq!(direct, zzz);
    // The real view opens (it matches nothing today).
    assert!(active(&storage, &view).await.is_empty());
}

/// VL002 unknown tag handle: `create_view` with a valid UUID that no tag has is
/// `tag_gone` and writes no row, also when the other tags exist; `tag=1`, cut
/// handles and malformed values too, and the result equals that for a malformed value.
#[tokio::test]
async fn unknown_tag_handles_cannot_build_a_view() {
    let storage = Storage::in_memory();
    let real = insert_tag(&storage, "RealTag").await;
    let before = view_rows(&storage).await;
    let real_and_unknown = format!("{real} {UNKNOWN}");
    let unknown = create_view(
        &storage,
        &ViewForm {
            tags: UNKNOWN,
            ..base("ghost")
        },
        None,
    )
    .await;
    let mixed = create_view(
        &storage,
        &ViewForm {
            tags: &real_and_unknown,
            ..base("ghost 2")
        },
        None,
    )
    .await;
    let malformed = create_view(
        &storage,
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
    let cut = &real[1..];
    for raw in [
        "1",
        cut,
        "x",
        "'; DROP TABLE tags;--",
        &format!("{{{real}}}"),
        &format!("{real}\0"),
    ] {
        let r = create_view(
            &storage,
            &ViewForm {
                tags: raw,
                ..base("ghost 4")
            },
            None,
        )
        .await;
        assert_eq!(code(&r), "tag_gone", "{raw:?}");
    }
    assert_eq!(view_rows(&storage).await, before);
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
#[tokio::test]
async fn hostile_values_are_rejected_and_write_nothing() {
    let storage = Storage::in_memory();
    let t = insert_tag(&storage, "T").await;
    let before = view_rows(&storage).await;
    let long_name = "n".repeat(51);
    let eleven: String = (1..=11)
        .map(|i| format!("00000000-0000-4000-8000-{i:012x}"))
        .collect::<Vec<_>>()
        .join(" ");
    let cases = refused_forms(&t, &long_name, &eleven);
    for (form, want) in &cases {
        let r = create_view(&storage, form, None).await;
        assert_eq!(code(&r), *want, "{:?}", form.name);
    }
    assert_eq!(view_rows(&storage).await, before);
    // Same tag twice counts once; ten tags are fine.
    let doubled = format!("{t} {t}");
    assert!(
        create_view(
            &storage,
            &ViewForm {
                tags: &doubled,
                ..base("dup")
            },
            Some(NOW)
        )
        .await
        .is_ok()
    );
    let (_, links) = view_rows(&storage).await;
    assert_eq!(links, 1);
}

/// VL002-A4: a name with SQL text is stored as text; the view lists and evaluates
/// normally and the tasks and tags are still there.
#[tokio::test]
async fn sql_text_in_a_name_is_just_data() {
    let storage = Storage::in_memory();
    task(&storage, "tagged", Some(D), None, &["T"]).await;
    let t = tag_handle(&storage, "T").await;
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
            &storage,
            &ViewForm {
                tags: &t,
                due_from: D,
                ..base(name)
            },
        )
        .await;
        let l = list(&storage, View::Custom(v), "UTC", Some(NOW))
            .await
            .unwrap();
        assert_eq!(sorted_titles(&l.active), ["tagged"]);
        assert_eq!(l.views.len(), i + 1);
        assert_eq!(l.views[i].name, name);
    }
    let (tasks, tags) = look(&storage, |book| (book.tasks.len(), book.tags.len())).await;
    assert_eq!((tasks, tags), (1, 1));
}

/// VL002: names are unique ignoring case and surrounding space (`view_name_taken`).
#[tokio::test]
async fn view_names_are_unique_ignoring_case() {
    let storage = Storage::in_memory();
    let form = ViewForm {
        due_from: D,
        ..base("Work")
    };
    mk(&storage, &form).await;
    for name in ["Work", "work", "WORK", "  work  "] {
        let r = create_view(
            &storage,
            &ViewForm {
                due_from: D,
                ..base(name)
            },
            Some(NOW),
        )
        .await;
        assert_eq!(code(&r), "view_name_taken", "{name:?}");
    }
    let again = create_view(&storage, &form, Some(NOW)).await;
    assert_eq!(code(&again), "view_name_taken");
}

/// VL002: 20 views, the 21st is `view_limit`; 5 per rolling minute, the
/// 6th is `view_rate` and a creation a minute later works again.
#[tokio::test]
async fn view_limit_and_rate() {
    let storage = Storage::in_memory();
    seed_views(&storage, 20).await;
    let before = view_rows(&storage).await;
    let r = create_view(
        &storage,
        &ViewForm {
            due_from: D,
            ..base("21st")
        },
        None,
    )
    .await;
    assert_eq!(code(&r), "view_limit");
    assert_eq!(view_rows(&storage).await, before);

    // Start the rate part from an empty table.
    remove_rows(&storage, |book| &mut book.views, |_| true).await;
    for i in 0..5 {
        create_view(
            &storage,
            &ViewForm {
                due_from: D,
                ..base(&format!("v{i}"))
            },
            Some(NOW),
        )
        .await
        .unwrap();
    }
    let before = view_rows(&storage).await;
    let r = create_view(
        &storage,
        &ViewForm {
            due_from: D,
            ..base("6th")
        },
        Some(NOW + 30),
    )
    .await;
    assert_eq!(code(&r), "view_rate");
    assert_eq!(view_rows(&storage).await, before);
    let r = create_view(
        &storage,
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
#[tokio::test]
async fn concurrent_creates_at_19_views_end_with_exactly_20() {
    let storage = Storage::in_memory();
    seed_views(&storage, 19).await;
    let results = bounded(async {
        let mut joins = Vec::new();
        for i in 0..30 {
            let storage = storage.clone();
            joins.push(tokio::spawn(async move {
                create_view(
                    &storage,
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
    let (total, _) = view_rows(&storage).await;
    assert_eq!(total, 20);
}

/// VL002-A7: 30 concurrent creates of `Work`, `work` and `WORK` end with one view,
/// the rest `view_name_taken`, and no server error; the same for `İstanbul` and
/// `istanbul`, which follow the lowercase rule (two different keys).
#[tokio::test]
async fn concurrent_creates_of_one_name_make_one_view() {
    let storage = Storage::in_memory();
    let results = bounded(async {
        let mut joins = Vec::new();
        for i in 0..30 {
            let storage = storage.clone();
            joins.push(tokio::spawn(async move {
                let name = ["Work", "work", "WORK"][i % 3];
                create_view(
                    &storage,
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
    let (total, _) = view_rows(&storage).await;
    assert_eq!(total, 1);

    let results = bounded(async {
        let mut joins = Vec::new();
        for i in 0..30 {
            let storage = storage.clone();
            joins.push(tokio::spawn(async move {
                let name = ["\u{0130}stanbul", "istanbul", "\u{0130}STANBUL", "ISTANBUL"][i % 4];
                create_view(
                    &storage,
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
    let keys = look(&storage, |book| {
        let keys = book.views.iter().map(|(_, view)| name_key(&view.name));
        keys.collect::<BTreeSet<String>>()
    })
    .await;
    assert_eq!(keys.len(), 3, "work plus two istanbul keys: {keys:?}");
}

/// VL002-A9: a failing create (bad tag handle, `view_limit`, a bad date, a taken
/// name) leaves no view and no link.
#[tokio::test]
async fn a_failing_create_leaves_no_view_and_no_link() {
    let storage = Storage::in_memory();
    let own = insert_tag(&storage, "Own").await;
    let both = format!("{own} {UNKNOWN}");
    let before = view_rows(&storage).await;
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
        assert_eq!(code(&create_view(&storage, &form, None).await), want);
    }
    assert_eq!(view_rows(&storage).await, before);
    // A taken name leaves no extra link.
    let first = ViewForm {
        tags: &own,
        ..base("Same")
    };
    create_view(&storage, &first, Some(NOW)).await.unwrap();
    let after_first = view_rows(&storage).await;
    assert_eq!(after_first, (before.0 + 1, before.1 + 1));
    let r = create_view(
        &storage,
        &ViewForm {
            tags: &own,
            ..base("same")
        },
        Some(NOW),
    )
    .await;
    assert_eq!(code(&r), "view_name_taken");
    assert_eq!(view_rows(&storage).await, after_first);
    // view_limit with a tag leaves no link either.
    let tag = insert_tag(&storage, "T").await;
    seed_views(&storage, 20).await;
    let before = view_rows(&storage).await;
    let r = create_view(
        &storage,
        &ViewForm {
            tags: &tag,
            ..base("over")
        },
        None,
    )
    .await;
    assert_eq!(code(&r), "view_limit");
    assert_eq!(view_rows(&storage).await, before);
}

/// VL002 / TA001: a view that uses a tag keeps the tag when the last task link of
/// that tag is removed, and the view still evaluates (to nothing).
#[tokio::test]
async fn a_tag_used_by_a_view_survives_losing_its_tasks() {
    let storage = Storage::in_memory();
    let h = task(&storage, "tagged", None, None, &["Keep"]).await;
    let keep = tag_handle(&storage, "Keep").await;
    let v = mk(
        &storage,
        &ViewForm {
            tags: &keep,
            ..base("keeps")
        },
    )
    .await;
    assert_eq!(active(&storage, &v).await, ["tagged"]);
    remove_task_tag(&storage, &h, &keep).await.unwrap();
    let names = tag_names(&storage).await;
    assert_eq!(names, ["Keep"]);
    assert!(active(&storage, &v).await.is_empty());
    // The tag still counts in the pane.
    let l = list(&storage, View::All, "UTC", Some(NOW)).await.unwrap();
    assert_eq!(l.tags.len(), 1);
    // Adding it again by name reuses it (no second tag).
    add_task_tag(&storage, &h, "keep", None).await.unwrap();
    assert_eq!(active(&storage, &v).await, ["tagged"]);
}

/// VL002 / views.md: the create form is prefilled from a custom view with `all`:
/// its tags, and a start or due date only when that range is one exact day; open
/// or longer ranges and the window are not prefilled; `any` prefills nothing.
#[tokio::test]
async fn prefill_from_a_custom_view() {
    let storage = Storage::in_memory();
    task(&storage, "x", None, None, &["Alpha", "Beta"]).await;
    let (alpha, beta) = (
        tag_handle(&storage, "Alpha").await,
        tag_handle(&storage, "Beta").await,
    );
    let both = format!("{alpha} {beta}");
    let prefill = |view: String| {
        let storage = storage.clone();
        async move {
            list(&storage, View::Custom(view), "UTC", Some(NOW))
                .await
                .unwrap()
                .prefill
        }
    };
    let v = mk(
        &storage,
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
        &storage,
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
        &storage,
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
    let l = list(&storage, View::All, "UTC", Some(NOW)).await.unwrap();
    assert_eq!(l.prefill, crate::tasks::api::Prefill::default());
}

/// VL002 (prefill, normal rules): a tampered date or an unknown tag handle in a
/// create is rejected by the normal rules (`date_*`, `tag_gone`) and writes nothing.
#[tokio::test]
async fn tampered_prefill_is_rejected_by_create() {
    let storage = Storage::in_memory();
    use crate::tasks::book::create::NewTask;
    let before = super::count(&storage).await;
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
        let r = create(&storage, &new, None).await;
        assert_eq!(code(&r), want);
    }
    assert_eq!(super::count(&storage).await, before);
}
