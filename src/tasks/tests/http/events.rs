//! HTTP tests for events (EV001): `create_event` and `list_recurring_tasks`
//! through the real router (session, Origin, status codes, limits), the event
//! page (pane, header, markers, prefill, unknown handles) and the escaping of the
//! event name. Database-level rules are in `events.rs`.

use axum::http::{StatusCode, header};
use leptos::server_fn::ServerFn;
use sqlx::PgPool;

use super::{
    BAD_ORIGINS, Call, api, enc, invalid_cookies, login,
    pages::{attr, markup, tag_with, tags},
    send, world,
};
use crate::tasks::{
    api::ListTasks,
    event_api::{CreateEvent, ListRecurringTasks},
    messages::task_error_message,
    recurrence::RecurFields,
    service::{NewTask, create},
    tests::{
        NOW, UNKNOWN, add, insert_tag, link,
        views::{seed_events, seed_views},
    },
};

const WEEKLY: RecurFields<'static> = RecurFields {
    recur: "weekly",
    n: "",
    unit: "",
    weekday: "1",
    month: "",
    day: "",
    until: "",
};

/// The body of a `create_event` call.
fn body(name: &str, start: &str, end: &str, tags: &str, pauses: &str) -> String {
    format!(
        "name={}&start_date={}&end_date={}&tags={}&pauses={}",
        enc(name),
        enc(start),
        enc(end),
        enc(tags),
        enc(pauses)
    )
}

/// A read-only call (no `Origin` needed) asking for JSON.
fn read(path: &str, body: impl Into<String>, token: &str) -> Call<'static> {
    let mut call = Call::post(path, body).json().session(token);
    call.origin = None;
    call
}

/// A recurring weekly task due `due`; returns its handle.
async fn weekly(pool: &PgPool, title: &str, due: &str) -> String {
    let id = create(
        pool,
        &NewTask {
            title,
            due,
            start: "",
            tags: "",
            recur: WEEKLY,
            remind: "",
        },
        Some(NOW),
    )
    .await
    .unwrap();
    sqlx::query_scalar("SELECT public_id::text FROM tasks WHERE id = $1")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// `world` plus the event tables.
async fn ev_world(pool: &PgPool) -> String {
    let c: (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM events), (SELECT count(*) FROM event_tags),
                (SELECT count(*) FROM event_pauses)",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    format!("{} {c:?}", world(pool).await)
}

/// Creates an event directly and returns its handle.
async fn direct_event(pool: &PgPool, name: &str, tag: &str, k: i64) -> String {
    let form = crate::tasks::events::EventForm {
        name,
        start: "2026-12-01",
        end: "2026-12-05",
        tags: tag,
        pauses: "",
    };
    crate::tasks::event_store::create_event(pool, &form, Some(1_700_000_000 + k * 100))
        .await
        .unwrap()
        .id
}

/// EV001: `create_event` returns the event as JSON (id, name, dates, paused), it is
/// stored with its tags and pauses, no database ids leak, and the page opens.
#[sqlx::test]
async fn create_event_returns_the_link_and_stores_it(pool: PgPool) {
    let token = login(&pool).await;
    let (_, tag) = insert_tag(&pool, "Trip").await;
    let task = weekly(&pool, "trash", "2026-11-09").await;
    let router = super::app(&pool);
    let r = send(
        &router,
        api(
            CreateEvent::PATH,
            body(" Holiday ", "2026-11-09", "2026-11-15", &tag, &task),
            &token,
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.headers[header::CONTENT_TYPE], "application/json");
    assert_eq!(r.headers[header::CACHE_CONTROL], "private, no-store");
    assert!(r.body.contains("\"name\":\"Holiday\""), "{}", r.body);
    assert!(r.body.contains("\"paused\":1"), "{}", r.body);
    assert!(!r.body.contains("user_id"));
    let handle: String = sqlx::query_scalar("SELECT public_id::text FROM events")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(r.body.contains(&handle));
    let due: String =
        sqlx::query_scalar("SELECT due_date::text FROM tasks WHERE public_id = $1::uuid")
            .bind(&task)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(due, "2026-11-16", "paused task moved after the end");
    let page = send(
        &router,
        Call::get(&format!("/?view=event:{handle}")).session(&token),
    )
    .await;
    assert_eq!(page.status, StatusCode::OK);
    let html = markup(&page.body);
    let current = tag_with(&html, "aria-current=\"page\"").expect("current view marked");
    assert_eq!(
        attr(current, "href").unwrap(),
        format!("/?view=event:{handle}")
    );
    assert!(html.contains("1 task paused"), "{html}");
}

/// EV001-A1, A2: invalid values are 400 with their code (404 for a tag or task
/// handle), nothing is written and the name is never echoed.
#[sqlx::test]
async fn invalid_events_are_rejected_with_codes_and_write_nothing(pool: PgPool) {
    let token = login(&pool).await;
    let (_, tag) = insert_tag(&pool, "T").await;
    let plain = add(&pool, "plain", None, None).await.1;
    let rec = weekly(&pool, "rec", "2026-11-09").await;
    let before = ev_world(&pool).await;
    let router = super::app(&pool);
    let long = "n".repeat(51);
    let eleven: String = (1..=11)
        .map(|i| format!("00000000-0000-4000-8000-{i:012x}"))
        .collect::<Vec<_>>()
        .join(" ");
    let fifty_one: String = (1..=51)
        .map(|i| format!("00000000-0000-4000-8000-{i:012x}"))
        .collect::<Vec<_>>()
        .join(" ");
    let (s, e) = ("2026-12-01", "2026-12-05");
    let bad = StatusCode::BAD_REQUEST;
    let gone = StatusCode::NOT_FOUND;
    let cases: Vec<(String, StatusCode, &str)> = vec![
        (body("", s, e, &tag, ""), bad, "view_name_empty"),
        (body(&long, s, e, &tag, ""), bad, "view_name_long"),
        (
            body(&"x".repeat(10_000), s, e, &tag, ""),
            bad,
            "view_name_long",
        ),
        (body("a\nb", s, e, &tag, ""), bad, "view_name_chars"),
        (body("a\u{202E}b", s, e, &tag, ""), bad, "view_name_chars"),
        (body("v", e, s, &tag, ""), bad, "date_order"),
        (body("v", "1999-12-31", e, &tag, ""), bad, "date_range"),
        (body("v", s, "2101-01-01", &tag, ""), bad, "date_range"),
        (body("v", "2026-02-30", e, &tag, ""), bad, "date_invalid"),
        (
            body("v", s, "2026-12-05'; --", &tag, ""),
            bad,
            "date_invalid",
        ),
        (body("v", "", e, &tag, ""), bad, "date_invalid"),
        (body("v", s, e, "", ""), bad, "event_tags"),
        (body("v", s, e, &eleven, ""), bad, "view_tags"),
        (body("v", s, e, &tag, &fifty_one), bad, "event_pauses"),
        (body("v", s, e, UNKNOWN, ""), gone, "tag_gone"),
        (body("v", s, e, "1", ""), gone, "tag_gone"),
        (body("v", s, e, "zzz", ""), gone, "tag_gone"),
        (body("v", s, e, &tag, UNKNOWN), gone, "task_gone"),
        (body("v", s, e, &tag, "zzz"), gone, "task_gone"),
        (body("v", s, e, &tag, "1"), gone, "task_gone"),
        (body("v", s, e, &tag, &plain), gone, "task_gone"),
        (
            body("v", s, e, &tag, &format!("{rec} {plain}")),
            gone,
            "task_gone",
        ),
    ];
    for (b, status, code) in cases {
        let r = send(&router, api(CreateEvent::PATH, b, &token)).await;
        assert_eq!(r.status, status, "{code}: {}", r.body);
        assert_eq!(r.body, format!("ServerError|{code}"));
    }
    // Missing fields are a client error, nothing written.
    let r = send(&router, api(CreateEvent::PATH, "name=v", &token)).await;
    assert_ne!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(ev_world(&pool).await, before);
}

/// EV001-A2: a name used by a custom view (any case) is 400 `view_name_taken`,
/// and the other way round.
#[sqlx::test]
async fn name_collision_with_a_custom_view_over_http(pool: PgPool) {
    let token = login(&pool).await;
    let (_, tag) = insert_tag(&pool, "T").await;
    let router = super::app(&pool);
    let view_body = |name: &str| {
        format!(
            "name={}&match_mode=all&tags=&start_from=&start_to=&due_from=2026-11-01&due_to=&window_basis=&window_days=",
            enc(name)
        )
    };
    let r = send(
        &router,
        api(
            crate::tasks::view_api::CreateView::PATH,
            view_body("Work"),
            &token,
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let r = send(
        &router,
        api(
            CreateEvent::PATH,
            body("wORK", "2026-12-01", "2026-12-02", &tag, ""),
            &token,
        ),
    )
    .await;
    assert_eq!(
        (r.status, r.body.as_str()),
        (StatusCode::BAD_REQUEST, "ServerError|view_name_taken")
    );
    let r = send(
        &router,
        api(
            CreateEvent::PATH,
            body("Trip", "2026-12-01", "2026-12-02", &tag, ""),
            &token,
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let after = ev_world(&pool).await;
    let r = send(
        &router,
        api(
            crate::tasks::view_api::CreateView::PATH,
            view_body("TRIP"),
            &token,
        ),
    )
    .await;
    assert_eq!(
        (r.status, r.body.as_str()),
        (StatusCode::BAD_REQUEST, "ServerError|view_name_taken")
    );
    assert_eq!(ev_world(&pool).await, after);
}

/// EV001-A3: a foreign, `null` or missing `Origin` is 403 `origin` and nothing is
/// written (not even the move of a paused task).
#[sqlx::test]
async fn foreign_or_missing_origin_writes_nothing(pool: PgPool) {
    let token = login(&pool).await;
    let (_, tag) = insert_tag(&pool, "T").await;
    let task = weekly(&pool, "trash", "2026-11-09").await;
    let before = ev_world(&pool).await;
    let router = super::app(&pool);
    for origin in BAD_ORIGINS {
        let r = send(
            &router,
            api(
                CreateEvent::PATH,
                body("E", "2026-11-09", "2026-11-15", &tag, &task),
                &token,
            )
            .origin(origin),
        )
        .await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{origin:?}");
        assert_eq!(r.body, "ServerError|origin", "{origin:?}");
    }
    assert_eq!(ev_world(&pool).await, before);
}

/// EV001-A3: without a valid session `create_event` is 401 and writes nothing,
/// `list_recurring_tasks` is 401 with no data.
#[sqlx::test]
async fn no_session_writes_and_reads_nothing(pool: PgPool) {
    let (_, tag) = insert_tag(&pool, "T").await;
    let task = weekly(&pool, "TOPSECRET-RECURRING", "2026-11-09").await;
    let cookies = invalid_cookies(&pool).await;
    let before = ev_world(&pool).await;
    let router = super::app(&pool);
    for cookie in cookies {
        let mut call = Call::post(
            CreateEvent::PATH,
            body("E", "2026-11-09", "2026-11-15", &tag, &task),
        )
        .json();
        let mut list = Call::post(ListRecurringTasks::PATH, "").json();
        list.origin = None;
        if let Some(c) = &cookie {
            call = call.cookie(c.clone());
            list = list.cookie(c.clone());
        }
        let r = send(&router, call).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{cookie:?}");
        assert_eq!(r.body, "ServerError|unauthenticated", "{cookie:?}");
        let r = send(&router, list).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{cookie:?}");
        assert_eq!(r.body, "ServerError|unauthenticated", "{cookie:?}");
        assert!(!r.body.contains("TOPSECRET"));
    }
    assert_eq!(ev_world(&pool).await, before);
}

/// EV001: `list_recurring_tasks` returns the active recurring tasks with title and
/// rule text, nothing else.
#[sqlx::test]
async fn list_recurring_tasks_returns_the_checklist(pool: PgPool) {
    let token = login(&pool).await;
    let h = weekly(&pool, "Water plants", "2026-11-09").await;
    add(&pool, "plain-task", None, None).await;
    let r = send(
        &super::app(&pool),
        read(ListRecurringTasks::PATH, "", &token),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.headers[header::CACHE_CONTROL], "private, no-store");
    assert!(
        r.body.contains("Water plants") && r.body.contains(&h),
        "{}",
        r.body
    );
    assert!(!r.body.contains("plain-task"));
    assert!(!r.body.contains("user_id"));
}

/// EV001-A5: the 6th view-or-event within a minute is 400 `view_rate`; the 101st event
/// is 400 `event_limit`, and its message names the number.
#[sqlx::test]
async fn limits_over_http(pool: PgPool) {
    let token = login(&pool).await;
    let (_, tag) = insert_tag(&pool, "T").await;
    let router = super::app(&pool);
    for i in 0..5 {
        let r = send(
            &router,
            api(
                CreateEvent::PATH,
                body(&format!("e{i}"), "2026-12-01", "2026-12-02", &tag, ""),
                &token,
            ),
        )
        .await;
        assert_eq!(r.status, StatusCode::OK, "{i}: {}", r.body);
    }
    let r = send(
        &router,
        api(
            CreateEvent::PATH,
            body("e5", "2026-12-01", "2026-12-02", &tag, ""),
            &token,
        ),
    )
    .await;
    assert_eq!(
        (r.status, r.body.as_str()),
        (StatusCode::BAD_REQUEST, "ServerError|view_rate")
    );
    seed_events(&pool, 95).await;
    let before = ev_world(&pool).await;
    let r = send(
        &router,
        api(
            CreateEvent::PATH,
            body("101st", "2026-12-01", "2026-12-02", &tag, ""),
            &token,
        ),
    )
    .await;
    assert_eq!(
        (r.status, r.body.as_str()),
        (StatusCode::BAD_REQUEST, "ServerError|event_limit")
    );
    assert_eq!(ev_world(&pool).await, before);
    let text = task_error_message("event_limit");
    assert!(text.contains("100 events"), "{text}");
    let page = send(&router, Call::get("/?error=event_limit").session(&token)).await;
    assert!(page.body.contains(text), "message shown");
}

/// EV001-A5: the home page and an event page open with 100 events and 20 views, all of
/// them in the pane.
#[sqlx::test]
async fn pages_render_with_100_events(pool: PgPool) {
    let token = login(&pool).await;
    seed_events(&pool, 100).await;
    seed_views(&pool, 20).await;
    let router = super::app(&pool);
    let one: String = sqlx::query_scalar("SELECT public_id::text FROM events LIMIT 1")
        .fetch_one(&pool)
        .await
        .unwrap();
    for path in ["/".to_owned(), format!("/?view=event:{one}")] {
        let page = send(&router, Call::get(&path).session(&token)).await;
        assert_eq!(page.status, StatusCode::OK, "{path}");
        let html = markup(&page.body);
        let nav = html.split("<nav").nth(1).unwrap();
        let nav = nav.split("</nav>").next().unwrap();
        assert_eq!(nav.matches("href=\"/?view=event:").count(), 100, "{path}");
        for name in ["event1<", "event100<", "old1<", "old20<"] {
            assert!(nav.contains(name), "{path}: {name}");
        }
    }
}

/// EV001 (rendering): the pane lists custom views, then events (creation order) in
/// the Views list, each an `<a href="/?view=event:<uuid>">` with the name as text
/// and the dates; `aria-current` marks the current one; the "Create new Event"
/// button is next to "Create new View".
#[sqlx::test]
async fn pane_lists_events_after_custom_views(pool: PgPool) {
    let token = login(&pool).await;
    let (_, tag) = insert_tag(&pool, "T").await;
    let first = direct_event(&pool, "First event", &tag, 1).await;
    sqlx::query(
        "INSERT INTO views (name, name_key, match_mode, due_from, created_at)
         VALUES ('Custom one', 'custom one', 'all', DATE '2026-01-01', now())",
    )
    .execute(&pool)
    .await
    .unwrap();
    let second = direct_event(&pool, "Second event", &tag, 2).await;
    let router = super::app(&pool);
    for (path, current) in [
        ("/".to_owned(), "/?view=today".to_owned()),
        (
            format!("/?view=event:{first}"),
            format!("/?view=event:{first}"),
        ),
        (
            format!("/?view=event:{second}"),
            format!("/?view=event:{second}"),
        ),
    ] {
        let page = send(&router, Call::get(&path).session(&token)).await;
        assert_eq!(page.status, StatusCode::OK, "{path}");
        let html = markup(&page.body);
        let nav = html
            .split("<nav")
            .nth(1)
            .unwrap()
            .split("</nav>")
            .next()
            .unwrap();
        let views = nav
            .split_once("<h2>Views</h2>")
            .unwrap()
            .1
            .split_once("<h2>Tags</h2>")
            .unwrap()
            .0;
        let order: Vec<usize> = ["All</a>", ">Custom one<", "First event", "Second event"]
            .iter()
            .map(|s| views.find(s).unwrap_or_else(|| panic!("{path}: {s}")))
            .collect();
        assert!(order.windows(2).all(|w| w[0] < w[1]), "{path}: {order:?}");
        assert_eq!(views.matches("<li").count(), 6, "{path}");
        for h in [&first, &second] {
            assert!(
                tag_with(views, &format!("href=\"/?view=event:{h}\"")).is_some(),
                "{path}"
            );
        }
        assert!(views.contains("12-01"), "dates shown: {views}");
        assert_eq!(nav.matches("aria-current").count(), 1, "{path}");
        let marked = tag_with(nav, "aria-current=\"page\"").unwrap();
        assert_eq!(attr(marked, "href"), Some(current.as_str()), "{path}");
        let new_view = nav.find("Create new View").unwrap();
        let new_event = nav.find("Create new Event").unwrap();
        assert!(new_view < new_event);
        assert!(!nav.contains("<form") && !nav.contains("<input"));
    }
}

/// EV001: the event view shows only tasks with its tags, the header with dates and
/// the paused count; markers "No due date" / "Due date outside this phase" only for
/// tasks with no due date or due on or after the start (none for earlier). All
/// tasks are in the Before phase (EV001 phases), so they share its section's list.
#[sqlx::test]
async fn event_page_shows_tasks_header_and_markers(pool: PgPool) {
    let token = login(&pool).await;
    let (tag_id, tag) = insert_tag(&pool, "Trip").await;
    let (other, _) = insert_tag(&pool, "Other").await;
    for (title, due, tag) in [
        ("TASK-EARLY", Some("2026-11-30"), tag_id),
        ("TASK-ONSTART", Some("2026-12-01"), tag_id),
        ("TASK-INSIDE", Some("2026-12-03"), tag_id),
        ("TASK-NODUE", None, tag_id),
        ("TASK-OTHERTAG", None, other),
    ] {
        let (id, _) = add(&pool, title, due, None).await;
        link(&pool, id, tag).await;
    }
    add(&pool, "TASK-UNTAGGED", None, None).await;
    let r1 = weekly(&pool, "w1", "2027-03-01").await;
    let r2 = weekly(&pool, "w2", "2027-03-01").await;
    let form = crate::tasks::events::EventForm {
        name: "Holiday",
        start: "2026-12-01",
        end: "2026-12-05",
        tags: &tag,
        pauses: &format!("{r1} {r2}"),
    };
    let h = crate::tasks::event_store::create_event(&pool, &form, None)
        .await
        .unwrap()
        .id;
    let router = super::app(&pool);
    let page = send(
        &router,
        Call::get(&format!("/?view=event:{h}")).session(&token),
    )
    .await;
    assert_eq!(page.status, StatusCode::OK);
    assert_eq!(page.headers[header::CACHE_CONTROL], "private, no-store");
    let html = markup(&page.body);
    let list = html.split_once("<ol class=\"task-list\"").unwrap().1;
    let list = list.split("</ol>").next().unwrap();
    for shown in ["TASK-EARLY", "TASK-ONSTART", "TASK-INSIDE", "TASK-NODUE"] {
        assert!(list.contains(shown), "{shown}");
    }
    for hidden in ["TASK-OTHERTAG", "TASK-UNTAGGED"] {
        assert!(!list.contains(hidden), "{hidden}");
    }
    assert!(html.contains("2 tasks paused"), "{html}");
    assert!(html.contains("<h2>Holiday</h2>"));
    // Markers per row.
    let row = |title: &str| -> &str {
        let at = list.find(title).unwrap();
        let start = list[..at].rfind("<li").unwrap();
        let end = list[at..].find("</li>").unwrap() + at;
        &list[start..end]
    };
    assert!(!row("TASK-EARLY").contains("event-marker"));
    assert!(row("TASK-ONSTART").contains("Due date outside this phase"));
    assert!(row("TASK-INSIDE").contains("Due date outside this phase"));
    assert!(row("TASK-NODUE").contains("No due date"));
    assert_eq!(list.matches("event-marker").count(), 3);
    // The create form prefills the day before the start.
    let tag_el = tag_with(&html, "name=\"due_date\"").expect("due date field");
    assert_eq!(attr(tag_el, "value"), Some("2026-11-30"));
    // And the list function sends the tag as prefill.
    let r = send(
        &router,
        read(ListTasks::PATH, format!("view=event:{h}"), &token),
    )
    .await;
    assert!(r.body.contains("\"Trip\""), "{}", r.body);
    assert!(r.body.contains("2026-11-30"));
    // Other views show no markers.
    let page = send(&router, Call::get("/?view=all").session(&token)).await;
    assert!(!markup(&page.body).contains("event-marker"));
}

/// EV001: `event:<unknown>`, `event:zzz` and malformed variants render the same
/// page as Today, headers included, and `list_tasks` answers equally.
#[sqlx::test]
async fn unknown_event_handles_render_today(pool: PgPool) {
    let token = login(&pool).await;
    let (_, tag) = insert_tag(&pool, "T").await;
    direct_event(&pool, "Real", &tag, 1).await;
    let router = super::app(&pool);
    let today = send(&router, Call::get("/?view=today").session(&token)).await;
    let mut want = None;
    for v in [
        format!("event:{UNKNOWN}"),
        "event:zzz".to_owned(),
        "event:".to_owned(),
        "event:1".to_owned(),
    ] {
        let page = send(
            &router,
            Call::get(&format!("/?view={}", enc(&v))).session(&token),
        )
        .await;
        assert_eq!(page.status, StatusCode::OK, "{v}");
        let html = super::pages::stable_markup(&page.body);
        assert!(!html.contains("event-header"), "{v}");
        match &want {
            None => want = Some(html),
            Some(w) => assert_eq!(&html, w, "{v}"),
        }
        let l = send(
            &router,
            read(ListTasks::PATH, format!("view={}", enc(&v)), &token),
        )
        .await;
        assert!(l.body.contains("\"view\":\"today\""), "{v}: {}", l.body);
    }
    // Same as the Today page except for the current-view marker the pane uses.
    let a = super::pages::stable_markup(&today.body);
    assert_eq!(a, want.unwrap());
}

/// EV001-A2: hostile event names are escaped text nodes only: in no attribute,
/// href, id, URL or the page title, in the pane and in the event header.
#[sqlx::test]
async fn hostile_event_names_are_escaped_text_only(pool: PgPool) {
    let token = login(&pool).await;
    let (_, tag) = insert_tag(&pool, "T").await;
    let names = [
        "<script>alert(1)</script>",
        "\" onmouseover=x x=\"",
        "javascript:alert(1)",
        "../../login",
        "<img src=x onerror=alert(1)>",
    ];
    let mut handles = Vec::new();
    for (i, name) in names.iter().enumerate() {
        // Space the creations out so the rate limit does not apply.
        handles.push(direct_event(&pool, name, &tag, i as i64).await);
    }
    let router = super::app(&pool);
    let mut paths = vec!["/".to_owned(), "/?view=all".to_owned()];
    paths.extend(handles.iter().map(|h| format!("/?view=event:{h}")));
    for path in paths {
        let page = send(&router, Call::get(&path).session(&token)).await;
        assert_eq!(page.status, StatusCode::OK, "{path}");
        let html = markup(&page.body);
        assert!(!html.contains("<script>alert"), "{path}");
        assert!(!html.contains("<img src=x"), "{path}");
        assert!(
            html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"),
            "{path}"
        );
        assert!(html.contains("<title>Bocka</title>"), "{path}");
        for t in tags(&html) {
            for needle in ["onmouseover", "onerror", "alert(1)", "javascript:"] {
                assert!(!t.contains(needle), "{path}: {t}");
            }
            for name in ["id", "title", "aria-label", "value", "href"] {
                if let Some(v) = attr(t, name) {
                    assert!(!names.iter().any(|n| v.contains(n)), "{path}: {name}={v}");
                }
            }
        }
    }
}

/// EV001: the create-event dialog is in the page with its fields (name, two dates,
/// tag picker, a checklist host) and a Create button.
#[sqlx::test]
async fn create_event_dialog_has_its_controls(pool: PgPool) {
    let token = login(&pool).await;
    let page = send(&super::app(&pool), Call::get("/").session(&token)).await;
    let html = markup(&page.body);
    let start = html.find("<dialog aria-label=\"Event\"").expect("dialog");
    let dialog = html[start..].split("</dialog>").next().unwrap();
    for needle in [
        "Create new Event",
        "name=\"event_name\"",
        "name=\"event_start\"",
        "name=\"event_end\"",
        "<button type=\"submit\">Create</button>",
        "aria-label=\"Close\"",
    ] {
        assert!(dialog.contains(needle), "{needle}");
    }
}
