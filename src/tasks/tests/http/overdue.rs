//! Rendering tests of the overdue marker (TK002 "Overdue", TK002-A7,
//! `design/views.md` "What a row shows"): an active task due before today in the
//! owner's zone shows its date with the class `overdue` and a visually hidden
//! " (overdue)"; nothing else is marked. Dates are computed relative to today in
//! the zone used (no fixed calendar dates).

use crate::auth::tests::data::{add, complete_at, date_in, remove_tasks};
use crate::storage::file::Storage;

use super::{
    Call, login,
    pages::{markup, tags},
    send,
};

/// The markup of the row (`<li data-menu ...>`) whose title is `title`, in the
/// active list (`completed` false) or the completed area (`completed` true).
fn row<'a>(html: &'a str, title: &str, completed: bool) -> Option<&'a str> {
    let area = html.find("class=\"completed-area\"");
    let (from, to) = match (completed, area) {
        (false, Some(at)) => (0, at),
        (false, None) => (0, html.len()),
        (true, Some(at)) => (at, html.len()),
        (true, None) => return None,
    };
    let part = &html[from..to];
    let at = part.find(&format!(">{title}<"))?;
    let start = part[..at].rfind("<li data-menu")?;
    let end = part[at..].find("</li>").map_or(part.len(), |e| at + e);
    Some(&part[start..end])
}

/// True when the row's due date carries the overdue marker: the `overdue` class on
/// the date span and the hidden text, exactly once each.
fn marked(row: &str) -> bool {
    let class = row.matches("class=\"task-due overdue\"").count();
    let hidden = row
        .matches("<span class=\"visually-hidden\"> (overdue)</span>")
        .count();
    assert_eq!(class, hidden, "class and hidden text go together: {row}");
    assert!(class <= 1, "{row}");
    class == 1
}

/// The page of `path` for the session, in `zone` (`None`: no `tz` cookie), with
/// today in that zone before and after the request; retried when midnight passed
/// in between, so the expectation is about a known day.
async fn page_in(
    storage: &Storage,
    token: &str,
    path: &str,
    zone: Option<&str>,
) -> (String, String) {
    for _ in 0..3 {
        let before = date_in(zone.unwrap_or("UTC"), 0);
        let call = Call::get(path).session(token);
        let call = match zone {
            Some(z) => call.tz(z),
            None => call,
        };
        let reply = send(&super::app(storage), call).await;
        assert!(reply.status.is_success(), "{}", reply.status);
        let after = date_in(zone.unwrap_or("UTC"), 0);
        if before == after {
            return (markup(&reply.body), before);
        }
    }
    panic!("midnight passed three times");
}

/// TK002 Overdue: with today = D, an active task due D-1 (and one due a year ago)
/// is marked; tasks due D or D+1, without a due date, with only a past start date,
/// with a past start date and a future due date, and a task due D-1 completed
/// today are not marked.
#[tokio::test]
async fn only_active_tasks_due_before_today_are_marked() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let zone = "UTC";
    let d = |days| date_in(zone, days);
    let (yesterday, today, tomorrow, last_year) = (d(-1), d(0), d(1), d(-400));
    add(&storage, "DUE-YESTERDAY", Some(&yesterday), None).await;
    add(&storage, "DUE-LONG-AGO", Some(&last_year), None).await;
    add(&storage, "DUE-TODAY", Some(&today), None).await;
    add(&storage, "DUE-TOMORROW", Some(&tomorrow), None).await;
    add(&storage, "NO-DUE", None, None).await;
    add(&storage, "ONLY-PAST-START", None, Some(&yesterday)).await;
    add(
        &storage,
        "PAST-START-LATER-DUE",
        Some(&tomorrow),
        Some(&last_year),
    )
    .await;
    let done = add(&storage, "DONE-WAS-LATE", Some(&yesterday), None).await;
    complete_at(&storage, done, "now").await;

    let (html, now) = page_in(&storage, &token, "/?view=all", Some(zone)).await;
    if now != today {
        // Midnight passed after the fixtures were written; the dates no longer
        // say what the test means.
        return;
    }
    for title in ["DUE-YESTERDAY", "DUE-LONG-AGO"] {
        let r = row(&html, title, false).unwrap_or_else(|| panic!("{title}: {html}"));
        assert!(marked(r), "{title} is overdue: {r}");
    }
    for title in [
        "DUE-TODAY",
        "DUE-TOMORROW",
        "NO-DUE",
        "ONLY-PAST-START",
        "PAST-START-LATER-DUE",
    ] {
        let r = row(&html, title, false).unwrap_or_else(|| panic!("{title}: {html}"));
        assert!(!marked(r), "{title} is not overdue: {r}");
        assert!(!r.contains("overdue"), "{title}: {r}");
    }
    // The completed task is in the completed area only, and not red there.
    assert!(row(&html, "DONE-WAS-LATE", false).is_none(), "{html}");
    let r = row(&html, "DONE-WAS-LATE", true).expect("completed row");
    assert!(!r.contains("overdue"), "{r}");
    // A row that is not overdue keeps exactly the plain date span.
    let r = row(&html, "DUE-TOMORROW", false).unwrap();
    assert!(r.contains("<span class=\"task-due\">"), "{r}");
    // The shown date of the marked row is the normal short date.
    let r = row(&html, "DUE-YESTERDAY", false).unwrap();
    let shown = if yesterday[..4] == today[..4] {
        &yesterday[5..]
    } else {
        &yesterday[..]
    };
    assert!(
        r.contains(&format!("<span class=\"task-due overdue\">{shown}<")),
        "{r}"
    );
    // Exactly the two overdue rows are marked on the page.
    assert_eq!(html.matches("task-due overdue").count(), 2, "{html}");
}

/// TK002-A7: the marker is not only a colour: the hidden text is a text node in
/// the date span (read by screen readers), and it carries no attribute or markup
/// from the task.
#[tokio::test]
async fn the_overdue_marker_has_a_text_for_screen_readers() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let yesterday = date_in("UTC", -1);
    add(&storage, "<b>LATE</b>", Some(&yesterday), None).await;
    let (html, _) = page_in(&storage, &token, "/?view=all", Some("UTC")).await;
    if date_in("UTC", -1) != yesterday {
        return; // midnight passed after the fixture was written
    }
    assert!(html.contains("&lt;b&gt;LATE&lt;/b&gt;"), "{html}");
    let span = tags(&html)
        .into_iter()
        .find(|t| t.contains("task-due overdue"))
        .expect("overdue span");
    assert_eq!(span, "span class=\"task-due overdue\"");
    assert!(html.contains("<span class=\"visually-hidden\"> (overdue)</span>"));
    // The hidden-text class hides visually only (still in the accessibility tree).
    let css = include_str!("../../../../style/main.css");
    let rule = css
        .split(".visually-hidden {")
        .nth(1)
        .expect(".visually-hidden rule");
    let rule = rule.split('}').next().unwrap();
    assert!(!rule.contains("display: none") && !rule.contains("visibility: hidden"));
}

/// TK002 Overdue / A7: two `tz` zones on either side of midnight give different
/// results for a task due on the day in between. Kiritimati (UTC+14) is always at
/// least one calendar day ahead of Etc/GMT+12 (UTC-12), so a task due the day
/// before Kiritimati's today is overdue there and not overdue in Etc/GMT+12.
#[tokio::test]
async fn the_owner_zone_decides_what_is_overdue() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let (ahead, behind) = ("Pacific/Kiritimati", "Etc/GMT+12");
    for _ in 0..3 {
        remove_tasks(&storage).await;
        let between = date_in(ahead, -1);
        add(&storage, "IN-BETWEEN", Some(&between), None).await;
        let (html_ahead, today_ahead) = page_in(&storage, &token, "/?view=all", Some(ahead)).await;
        let (html_behind, today_behind) =
            page_in(&storage, &token, "/?view=all", Some(behind)).await;
        if date_in(ahead, -1) != between {
            continue; // midnight in Kiritimati passed; try again with a new date
        }
        assert!(today_behind <= between && between < today_ahead);
        let r = row(&html_ahead, "IN-BETWEEN", false).expect("row ahead");
        assert!(
            marked(r),
            "{ahead}: due {between}, today {today_ahead}: {r}"
        );
        let r = row(&html_behind, "IN-BETWEEN", false).expect("row behind");
        assert!(
            !marked(r),
            "{behind}: due {between}, today {today_behind}: {r}"
        );
        return;
    }
    panic!("midnight passed three times");
}

/// TK002-A7 / VL001-A3: a hostile or unknown `tz` cookie cannot move "today": the
/// marker then follows UTC like the rest of the page.
#[tokio::test]
async fn hostile_tz_cookies_mark_by_utc() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let yesterday = date_in("UTC", -1);
    let today = date_in("UTC", 0);
    add(&storage, "UTC-YESTERDAY", Some(&yesterday), None).await;
    add(&storage, "UTC-TODAY", Some(&today), None).await;
    let router = super::app(&storage);
    for tz in [
        "Europe/Nowhere",
        "'; DROP TABLE tasks;--",
        "+14:00",
        "pacific/kiritimati",
        "",
    ] {
        let reply = send(&router, Call::get("/?view=all").session(&token).tz(tz)).await;
        if date_in("UTC", 0) != today {
            return;
        }
        let html = markup(&reply.body);
        assert!(
            marked(row(&html, "UTC-YESTERDAY", false).expect("row")),
            "{tz:?}"
        );
        assert!(
            !marked(row(&html, "UTC-TODAY", false).expect("row")),
            "{tz:?}"
        );
    }
}

/// The marker is the same in the Today view, where overdue tasks are listed with
/// the tasks due today (views.md), so the owner can tell them apart there.
#[tokio::test]
async fn today_view_marks_only_the_late_tasks() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let yesterday = date_in("UTC", -1);
    let today = date_in("UTC", 0);
    add(&storage, "LATE-ONE", Some(&yesterday), None).await;
    add(&storage, "ON-TIME", Some(&today), None).await;
    let (html, now) = page_in(&storage, &token, "/?view=today", Some("UTC")).await;
    if now != today {
        return;
    }
    let late = row(&html, "LATE-ONE", false).expect("overdue task in Today");
    assert!(marked(late), "{late}");
    let on_time = row(&html, "ON-TIME", false).expect("task due today");
    assert!(!marked(on_time), "{on_time}");
}

/// The stylesheet: the overdue date uses the `--error` token (no colour literal),
/// outside any media query, and `--error` has a contrast of at least 4.5:1 on the
/// page background and the surface in both colour sets (TK002-A7).
#[test]
fn overdue_uses_the_error_token_with_enough_contrast() {
    let css = super::appearance::css();
    let plain = super::appearance::strip_comments(&css);
    let rule = plain
        .split(".task-due.overdue {")
        .nth(1)
        .expect(".task-due.overdue rule");
    let body = rule.split('}').next().unwrap();
    assert_eq!(body.trim(), "color: var(--error);");
    let at = plain.find(".task-due.overdue {").unwrap();
    // Not inside an @media block: every `@media` before it is closed before it.
    let before = &plain[..at];
    assert_eq!(
        before.matches('{').count(),
        before.matches('}').count(),
        "the overdue rule is at the top level"
    );
    for (set, selector) in [("light", ":root {"), ("dark", ":root[data-theme=\"dark\"]")] {
        let tokens = super::appearance::tokens_of(&css, selector);
        let get = |name: &str| {
            tokens
                .iter()
                .find(|(k, _)| k == name)
                .unwrap_or_else(|| panic!("{set}: no {name}"))
                .1
                .clone()
        };
        for bg in ["--bg", "--surface"] {
            let ratio = super::appearance::contrast(&get("--error"), &get(bg));
            assert!(ratio >= 4.5, "{set}: --error on {bg} is {ratio:.2}:1");
        }
    }
}
