//! HTTP tests for moving tasks between the phases of an event view (EV007,
//! `design/events.md` "Moving between phases") and for repeating tasks in an event
//! view (EV006, "Repeating tasks in an event view"), through the real router: the
//! call a drop, "Move to <phase>" and Undo make (`set_task_event_phase` for the
//! event of the view), its effect on the other events and on the due date, the
//! server-rendered sections (`data-phase`, the task in its new section with its
//! marker, no drop target before a drag), and the page after a repeating task was
//! checked and unchecked. The refusals, Origin and session checks of
//! `set_task_event_phase` are in `phases.rs`; the drag itself is in
//! `scripts/browser-test.py` (`phase_moves`).

use crate::auth::tests::data::{
    add, change_at, create, create_event, date_in, due_of, insert_tag, link, phases,
};
use crate::storage::file::Storage;
use axum::http::StatusCode;
use leptos::server_fn::ServerFn;

use super::{
    BAD_ORIGINS, Call, api, enc, login,
    pages::{attr, markup, tags},
    send,
};
use crate::clock::{self, SECOND};
use crate::tasks::{book::create::NewTask, event_api::SetTaskEventPhase, recurrence::RecurFields};

/// Creates an event directly (no pauses); `k` spaces the creations out so the
/// rate never applies. Returns its handle.
async fn event(
    storage: &Storage,
    name: &str,
    start: &str,
    end: &str,
    tags: &str,
    k: i64,
) -> String {
    let form = crate::tasks::events::EventForm {
        name,
        start,
        end,
        tags,
        pauses: "",
    };
    create_event(storage, &form, 1_700_000_000 + k * 100).await
}

/// The body of a `set_task_event_phase` call, as the page sends it.
fn body(task: &str, event: &str, phase: &str) -> String {
    format!(
        "task={}&event={}&phase={}",
        enc(task),
        enc(event),
        enc(phase)
    )
}

/// One section (from its `<section` to `</section>`) of an event page by its
/// heading id.
fn section<'a>(html: &'a str, word: &str) -> &'a str {
    let id = format!("id=\"phase-{word}\"");
    let at = html
        .find(&id)
        .unwrap_or_else(|| panic!("no heading {word}"));
    let start = html[..at].rfind("<section").unwrap();
    let end = html[at..].find("</section>").unwrap() + at;
    &html[start..end]
}

/// The `<li>` of a row in `area` by its title.
fn row(area: &str, title: &str) -> String {
    let at = area
        .find(title)
        .unwrap_or_else(|| panic!("{title} not in {area}"));
    let start = area[..at].rfind("<li").unwrap();
    let end = area[at..].find("</li>").unwrap() + at;
    area[start..end].to_owned()
}

/// The page of an event view.
async fn event_page(router: &axum::Router, ev: &str, token: &str) -> String {
    let page = send(
        router,
        Call::get(&format!("/?view=event:{ev}")).session(token),
    )
    .await;
    assert_eq!(page.status, StatusCode::OK);
    markup(&page.body)
}

/// The part of an event page with the four sections (before the completed area).
fn active_part(html: &str) -> &str {
    let first = html.find("id=\"phase-before\"").expect("sections");
    let start = html[..first].rfind("<section").unwrap();
    let end = html[start..]
        .find("completed-heading")
        .map_or(html.len(), |e| start + e);
    &html[start..end]
}

/// EV007 checks 1, 4 and 5 (EV007-A1, A2): the call of a drop or "Move to During"
/// sets the phase for the event of the view only: the task is in the new section
/// after a reload, with the marker as its due date doesn't fit, the due date is
/// unchanged, and its phase in another event is unchanged. Undo (the same call
/// with the old phase) puts it back.
#[tokio::test]
async fn a_move_changes_only_the_event_of_the_view() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let trip = insert_tag(&storage, "Trip").await;
    let ev = event(&storage, "Holiday", "2026-12-10", "2026-12-14", &trip, 1).await;
    let other = event(&storage, "Week", "2026-12-01", "2026-12-20", &trip, 2).await;
    let task = add(&storage, "Pack", Some("2026-12-09"), None).await;
    link(&storage, &task, &trip).await;
    let router = super::app(&storage);
    // Its phase in the other event is After.
    let r = send(
        &router,
        api(
            SetTaskEventPhase::PATH,
            body(&task, &other, "after"),
            &token,
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let html = event_page(&router, &ev, &token).await;
    let all = active_part(&html);
    assert!(section(all, "before").contains("Pack"));
    assert!(!row(section(all, "before"), "Pack").contains("event-marker"));

    // The move (a drop on During, or the menu item).
    let r = send(
        &router,
        api(SetTaskEventPhase::PATH, body(&task, &ev, "during"), &token),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(
        phases(&storage).await,
        {
            let mut want = vec![
                (ev.clone(), task.clone(), "during".to_owned()),
                (other.clone(), task.clone(), "after".to_owned()),
            ];
            want.sort();
            want
        },
        "the other event keeps After"
    );
    assert_eq!(due_of(&storage, &task).await.as_deref(), Some("2026-12-09"));
    let html = event_page(&router, &ev, &token).await;
    let all = active_part(&html);
    assert!(!section(all, "before").contains("Pack"));
    let moved = row(section(all, "during"), "Pack");
    assert!(moved.contains("Due date outside this phase"), "{moved}");
    // The other event's page shows it in After.
    let html = event_page(&router, &other, &token).await;
    assert!(section(active_part(&html), "after").contains("Pack"));

    // Undo: the previous phase again (Before deletes the row).
    let r = send(
        &router,
        api(SetTaskEventPhase::PATH, body(&task, &ev, "before"), &token),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(
        phases(&storage).await,
        [(other.clone(), task.clone(), "after".to_owned())]
    );
    let html = event_page(&router, &ev, &token).await;
    let all = active_part(&html);
    assert!(section(all, "before").contains("Pack"));
    assert!(!section(all, "during").contains("Pack"));
    assert_eq!(due_of(&storage, &task).await.as_deref(), Some("2026-12-09"));
}

/// EV007-A2: the call a drop makes from a foreign site writes nothing; a call for
/// an event the task is not part of is refused (`event_not_member`) and leaves its
/// other phases alone.
#[tokio::test]
async fn a_move_from_another_site_or_into_a_foreign_event_writes_nothing() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let trip = insert_tag(&storage, "Trip").await;
    let home = insert_tag(&storage, "home").await;
    let ev = event(&storage, "Holiday", "2026-12-10", "2026-12-14", &trip, 1).await;
    let foreign = event(&storage, "House", "2026-12-10", "2026-12-14", &home, 2).await;
    let task = add(&storage, "Pack", Some("2026-12-09"), None).await;
    link(&storage, &task, &trip).await;
    let router = super::app(&storage);
    let r = send(
        &router,
        api(SetTaskEventPhase::PATH, body(&task, &ev, "after"), &token),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let before = phases(&storage).await;
    for origin in BAD_ORIGINS {
        let call = api(SetTaskEventPhase::PATH, body(&task, &ev, "during"), &token).origin(origin);
        let r = send(&router, call).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{origin:?}");
    }
    let r = send(
        &router,
        api(
            SetTaskEventPhase::PATH,
            body(&task, &foreign, "during"),
            &token,
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.body);
    assert_eq!(r.body, "ServerError|event_not_member");
    assert_eq!(phases(&storage).await, before);
}

/// EV007 (`design/events.md`): every section of an event view names its phase in
/// `data-phase` (the touch drag reads it); no section is a drop target before a
/// drag; other views have no `data-phase`.
#[tokio::test]
async fn sections_name_their_phase() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let trip = insert_tag(&storage, "Trip").await;
    let ev = event(&storage, "Holiday", "2026-12-10", "2026-12-14", &trip, 1).await;
    let id = add(&storage, "Pack", Some("2026-12-09"), None).await;
    link(&storage, id, &trip).await;
    let router = super::app(&storage);
    let html = event_page(&router, &ev, &token).await;
    let found: Vec<&str> = tags(&html)
        .into_iter()
        .filter(|t| t.starts_with("section") && t.contains("phase-section"))
        .map(|t| {
            assert!(!t.contains("drop-target"), "{t}");
            assert!(!t.contains("drop-hover"), "{t}");
            attr(t, "data-phase").unwrap_or("")
        })
        .collect();
    assert_eq!(found, ["before", "start_day", "during", "after"]);
    for path in [
        "/".to_owned(),
        "/?view=all".to_owned(),
        format!("/?view=tag:{trip}"),
    ] {
        let page = send(&router, Call::get(&path).session(&token)).await;
        assert!(!markup(&page.body).contains("data-phase"), "{path}");
    }
}

/// EV006 on the page: a weekly task in Before, checked into a date after its
/// phase, is not in the sections but in the completed area; unchecking it brings
/// it back to Before without a marker.
#[tokio::test]
async fn a_checked_repeating_task_leaves_the_sections() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let trip = insert_tag(&storage, "Trip").await;
    // The event starts the day after tomorrow.
    let [today, start, end] = [0, 2, 4].map(|days| date_in("UTC", days));
    let ev = event(&storage, "Holiday", &start, &end, &trip, 1).await;
    let new = NewTask {
        title: "REPEATER",
        due: &today,
        start: "",
        tags: &trip,
        recur: RecurFields {
            recur: "interval",
            n: "7",
            unit: "day",
            weekday: "",
            month: "",
            day: "",
            until: "",
        },
        remind: "",
    };
    let task = create(&storage, &new, clock::now() / SECOND).await;
    let router = super::app(&storage);
    let html = event_page(&router, &ev, &token).await;
    assert!(section(active_part(&html), "before").contains("REPEATER"));

    change_at(&storage, clock::now() / SECOND, |book, now| {
        book.check_task(&task, &today, true, now).unwrap();
    })
    .await;
    let html = event_page(&router, &ev, &token).await;
    assert!(!active_part(&html).contains("REPEATER"), "hidden");
    let completed = &html[html.find("completed-heading").expect("completed area")..];
    assert_eq!(completed.matches("REPEATER").count(), 1, "{completed}");

    change_at(&storage, clock::now() / SECOND, |book, now| {
        book.uncheck_task(&task, now).unwrap();
    })
    .await;
    let html = event_page(&router, &ev, &token).await;
    let back = row(section(active_part(&html), "before"), "REPEATER");
    assert!(!back.contains("event-marker"), "{back}");
}
