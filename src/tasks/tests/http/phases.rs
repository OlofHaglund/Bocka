//! HTTP tests for event phases (EV001 update, `design/events.md` "Phases",
//! abuse case EV001-A7): `set_task_event_phase` through the real router (status
//! codes, Origin, session, hostile values), `create_task` with `event` and
//! `phase`, `get_task_detail`, and the event page (four sections with headings,
//! "No tasks.", "Add task", the Phase select with the hidden event field, markers
//! per phase, the 500-row cap). The rules of the data are in `../phases.rs`.

use crate::auth::tests::data::{
    UNKNOWN, add, add_many, add_task, count, create_event, day, insert_tag, link, phases,
    task_called,
};
use crate::storage::file::Storage;
use axum::http::StatusCode;
use leptos::server_fn::ServerFn;

use super::{
    BAD_ORIGINS, Call, MALFORMED, api, enc, invalid_cookies, login,
    pages::{attr, markup, tag_with, tags},
    redirects_to, send, world,
};
use crate::clock::{self, DAY, MINUTE};
use crate::tasks::{
    api::{CreateTask, GetTaskDetail},
    book::records::Task,
    event_api::SetTaskEventPhase,
    phases::Phase,
    tests::LIST_LIMIT,
};

/// Creates an event directly (no pauses); `k` spaces the creations out so the
/// rate never applies. Returns its handle.
async fn event(storage: &Storage, name: &str, start: &str, end: &str, tag: &str, k: i64) -> String {
    let form = crate::tasks::events::EventForm {
        name,
        start,
        end,
        tags: tag,
        pauses: "",
    };
    create_event(storage, &form, 1_700_000_000 + k * 100).await
}

/// The body of a `set_task_event_phase` call.
fn body(task: &str, event: &str, phase: &str) -> String {
    format!(
        "task={}&event={}&phase={}",
        enc(task),
        enc(event),
        enc(phase)
    )
}

/// A create form body in an event view, with the event handle and phase.
fn create_form(title: &str, due: &str, tags: &str, view: &str, event: &str, phase: &str) -> String {
    format!(
        "title={}&due_date={}&start_date=&tags={}&view={}&event={}&phase={}",
        enc(title),
        enc(due),
        enc(tags),
        enc(view),
        enc(event),
        enc(phase)
    )
}

/// The part of a page between the create area and the completed area: the four
/// phase sections of an event view.
fn sections(html: &str) -> &str {
    let first = html.find("id=\"phase-before\"").expect("sections");
    let start = html[..first].rfind("<section").expect("section element");
    let end = html[start..]
        .find("completed-heading")
        .map_or(html.len(), |e| start + e);
    &html[start..end]
}

/// One section (from its `<section` to `</section>`) by its heading id.
fn section<'a>(html: &'a str, word: &str) -> &'a str {
    let id = format!("id=\"phase-{word}\"");
    let at = html
        .find(&id)
        .unwrap_or_else(|| panic!("no heading {word}"));
    let start = html[..at].rfind("<section").unwrap();
    let end = html[at..].find("</section>").unwrap() + at;
    &html[start..end]
}

/// EV001 phases: a valid call returns the task as JSON with its events and the
/// new phase, writes the row, and Before deletes it again.
#[tokio::test]
async fn set_phase_returns_the_task_and_stores_the_row() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let trip = insert_tag(&storage, "Trip").await;
    let ev = event(&storage, "Holiday", "2026-12-10", "2026-12-14", &trip, 1).await;
    let task = add(&storage, "Pack", Some("2026-12-11"), None).await;
    link(&storage, &task, &trip).await;
    let router = super::app(&storage);
    let r = send(
        &router,
        api(SetTaskEventPhase::PATH, body(&task, &ev, "during"), &token),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert!(r.body.contains(&format!("\"id\":\"{task}\"")), "{}", r.body);
    assert!(
        r.body.contains(&format!(
            "{{\"id\":\"{ev}\",\"name\":\"Holiday\",\"phase\":\"during\"}}"
        )),
        "{}",
        r.body
    );
    assert!(!r.body.contains("event_id") && !r.body.contains("task_id"));
    assert_eq!(
        phases(&storage).await,
        [(ev.clone(), task.clone(), "during".into())]
    );
    // get_task_detail shows the same.
    let mut read = Call::post(GetTaskDetail::PATH, format!("task={task}"))
        .json()
        .session(&token);
    read.origin = None;
    let r = send(&router, read).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert!(r.body.contains("\"phase\":\"during\""), "{}", r.body);
    let r = send(
        &router,
        api(SetTaskEventPhase::PATH, body(&task, &ev, "before"), &token),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert!(r.body.contains("\"phase\":\"before\""));
    assert!(phases(&storage).await.is_empty());
}

/// EV001-A7: guessed, malformed or mixed handles, a non-member task, and bad
/// phase values answer with their code and status (no 500), the code only, and
/// write nothing.
#[tokio::test]
async fn set_phase_refusals_over_http() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let trip = insert_tag(&storage, "Trip").await;
    let work_id = insert_tag(&storage, "Work").await;
    let ev = event(&storage, "Holiday", "2026-12-10", "2026-12-14", &trip, 1).await;
    let member = add(&storage, "member", None, None).await;
    link(&storage, &member, &trip).await;
    let outsider = add(&storage, "outsider", None, None).await;
    link(&storage, &outsider, work_id).await;
    let router = super::app(&storage);
    // An existing row must survive every refusal.
    let r = send(
        &router,
        api(SetTaskEventPhase::PATH, body(&member, &ev, "after"), &token),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    let before = world(&storage).await;
    let long = "x".repeat(10_000);
    let (bad, gone) = (StatusCode::BAD_REQUEST, StatusCode::NOT_FOUND);
    let cases: Vec<(String, StatusCode, &str)> = vec![
        (body(&member, &ev, "DURING"), bad, "event_phase"),
        (body(&member, &ev, ""), bad, "event_phase"),
        (body(&member, &ev, "1"), bad, "event_phase"),
        (body(&member, &ev, &long), bad, "event_phase"),
        (body(&member, &ev, "during\0"), bad, "event_phase"),
        (body(&member, &ev, "<script>"), bad, "event_phase"),
        (body(UNKNOWN, &ev, "during"), gone, "task_gone"),
        (body("zzz", &ev, "during"), gone, "task_gone"),
        (body("", &ev, "during"), gone, "task_gone"),
        (body(&long, &ev, "during"), gone, "task_gone"),
        (body(&ev, &ev, "during"), gone, "task_gone"),
        (body(&member, UNKNOWN, "during"), gone, "event_gone"),
        (body(&member, "zzz", "during"), gone, "event_gone"),
        (body(&member, "", "during"), gone, "event_gone"),
        (body(&member, &long, "during"), gone, "event_gone"),
        (body(&member, &member, "during"), gone, "event_gone"),
        (body(&member, &trip, "during"), gone, "event_gone"),
        (body(&outsider, &ev, "during"), bad, "event_not_member"),
        (body(&outsider, &ev, "before"), bad, "event_not_member"),
    ];
    for (b, status, code) in cases {
        let r = send(&router, api(SetTaskEventPhase::PATH, b, &token)).await;
        assert_eq!(r.status, status, "{code}: {}", r.body);
        assert_eq!(r.body, format!("ServerError|{code}"));
        assert_eq!(world(&storage).await, before, "{code}");
    }
    // Missing fields are a 400 with the fixed text, nothing written.
    for b in ["task=x", "", "phase=during"] {
        let r = send(&router, api(SetTaskEventPhase::PATH, b, &token)).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{b:?}");
        assert_eq!(r.body, MALFORMED, "{b:?}");
    }
    assert_eq!(world(&storage).await, before);
}

/// EV001-A7 / A3: a foreign, `null` or missing `Origin` is 403 `origin` and
/// nothing is written; without a valid session it is 401 and nothing is written.
#[tokio::test]
async fn set_phase_needs_origin_and_session() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let trip = insert_tag(&storage, "Trip").await;
    let ev = event(&storage, "Holiday", "2026-12-10", "2026-12-14", &trip, 1).await;
    let task = add(&storage, "member", None, None).await;
    link(&storage, &task, &trip).await;
    let before = world(&storage).await;
    let router = super::app(&storage);
    for origin in BAD_ORIGINS {
        let r = send(
            &router,
            api(SetTaskEventPhase::PATH, body(&task, &ev, "during"), &token).origin(origin),
        )
        .await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{origin:?}");
        assert_eq!(r.body, "ServerError|origin", "{origin:?}");
    }
    for cookie in invalid_cookies(&storage).await {
        let mut call = Call::post(SetTaskEventPhase::PATH, body(&task, &ev, "during")).json();
        if let Some(c) = &cookie {
            call = call.cookie(c.clone());
        }
        let r = send(&router, call).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{cookie:?}");
        assert_eq!(r.body, "ServerError|unauthenticated", "{cookie:?}");
        assert!(!r.body.contains("member"));
    }
    assert_eq!(world(&storage).await, before);
}

/// EV001-A7 path 2: the create form in an event view with phase After writes the
/// After row; with another event's handle, a task without the event's tags, a
/// hostile event or phase value, it creates the task (redirect) and writes no row.
#[tokio::test]
async fn create_task_with_event_and_phase() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let trip = insert_tag(&storage, "Trip").await;
    let work = insert_tag(&storage, "Work").await;
    let ev = event(&storage, "Holiday", "2026-12-10", "2026-12-14", &trip, 1).await;
    let other = event(&storage, "Conference", "2027-01-10", "2027-01-12", &work, 2).await;
    let view = format!("event:{ev}");
    let router = super::app(&storage);
    let r = send(
        &router,
        Call::post(
            CreateTask::PATH,
            create_form("Unpack", "2026-12-15", &trip, &view, &ev, "after"),
        )
        .session(&token),
    )
    .await;
    assert!(
        redirects_to(&r, &format!("/?view={view}")),
        "{}",
        r.location()
    );
    let (unpack, _) = task_called(&storage, "Unpack").await;
    assert_eq!(
        phases(&storage).await,
        [(ev.clone(), unpack, "after".into())]
    );
    let long = "e".repeat(10_000);
    let cases = [
        (trip.as_str(), other.as_str(), "after"),
        ("", ev.as_str(), "during"),
        (work.as_str(), ev.as_str(), "during"),
        (trip.as_str(), UNKNOWN, "during"),
        (trip.as_str(), "zzz", "during"),
        (trip.as_str(), long.as_str(), "during"),
        (trip.as_str(), ev.as_str(), "DURING"),
        (trip.as_str(), ev.as_str(), long.as_str()),
        (trip.as_str(), ev.as_str(), ""),
    ];
    let before = phases(&storage).await;
    for (i, (tags, event, phase)) in cases.into_iter().enumerate() {
        let r = send(
            &router,
            Call::post(
                CreateTask::PATH,
                create_form(&format!("case {i}"), "", tags, &view, event, phase),
            )
            .session(&token),
        )
        .await;
        assert!(
            redirects_to(&r, &format!("/?view={view}")),
            "case {i}: {} {}",
            r.status,
            r.location()
        );
        assert_eq!(phases(&storage).await, before, "case {i}");
    }

    assert_eq!(count(&storage).await, 10);
    // A create without the new fields (an old page) still works.
    let r = send(
        &router,
        Call::post(
            CreateTask::PATH,
            format!("title=old&due_date=&start_date=&view={}", enc(&view)),
        )
        .session(&token),
    )
    .await;
    assert!(
        redirects_to(&r, &format!("/?view={view}")),
        "{}",
        r.location()
    );
}

/// EV001-A7: a create with event and phase from a foreign Origin or without a
/// session writes neither a task nor a row.
#[tokio::test]
async fn create_with_phase_needs_origin_and_session() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let trip = insert_tag(&storage, "Trip").await;
    let ev = event(&storage, "Holiday", "2026-12-10", "2026-12-14", &trip, 1).await;
    let before = world(&storage).await;
    let router = super::app(&storage);
    let form = create_form("x", "", &trip, &format!("event:{ev}"), &ev, "after");
    for origin in BAD_ORIGINS {
        send(
            &router,
            Call::post(CreateTask::PATH, form.clone())
                .session(&token)
                .origin(origin),
        )
        .await;
    }
    for cookie in invalid_cookies(&storage).await {
        let mut call = Call::post(CreateTask::PATH, form.clone());
        if let Some(c) = &cookie {
            call = call.cookie(c.clone());
        }
        send(&router, call).await;
    }
    assert_eq!(world(&storage).await, before);
}

/// EV001 phases, the event page: four sections in phase order with headings
/// `h3#phase-<word>`, each with an "Add task" button; an empty one says "No
/// tasks."; tasks are in their phase's section (newest first) with the markers
/// of the story; the completed area is one list below; the create form has the
/// Phase select (Before selected, four options) and the hidden event field.
#[tokio::test]
async fn event_page_has_four_sections_with_markers() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let trip = insert_tag(&storage, "Trip").await;
    let ev = event(&storage, "Holiday", "2026-12-10", "2026-12-14", &trip, 1).await;
    let mk = |title: &'static str, due: Option<&'static str>, k: i64| {
        let task = Task {
            title: title.into(),
            due: due.map(day),
            created_at: clock::now() - DAY + k * MINUTE,
            tags: vec![trip.clone()],
            ..Task::default()
        };
        add_task(&storage, task)
    };
    // Before: one fits, one on the start (outside), one without due date.
    mk("B-FIT", Some("2026-12-09"), 1).await;
    mk("B-ONSTART", Some("2026-12-10"), 2).await;
    mk("B-NODUE", None, 3).await;
    // During: one fits, one after the end (outside).
    let d_fit = mk("D-FIT", Some("2026-12-14"), 4).await;
    let d_out = mk("D-OUT", Some("2026-12-15"), 5).await;
    // After: one on the end (outside), one fits; newest first.
    let a_end = mk("A-ONEND", Some("2026-12-14"), 6).await;
    let a_fit = mk("A-FIT", Some("2026-12-15"), 7).await;
    let router = super::app(&storage);
    for (task, phase) in [
        (&d_fit, "during"),
        (&d_out, "during"),
        (&a_end, "after"),
        (&a_fit, "after"),
    ] {
        let r = send(
            &router,
            api(SetTaskEventPhase::PATH, body(task, &ev, phase), &token),
        )
        .await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    }
    let page = send(
        &router,
        Call::get(&format!("/?view=event:{ev}")).session(&token),
    )
    .await;
    assert_eq!(page.status, StatusCode::OK);
    let html = markup(&page.body);
    let all = sections(&html);
    // Headings in phase order, each an h3 with its id and label.
    let order: Vec<usize> = [
        "<h3 id=\"phase-before\">Before</h3>",
        "<h3 id=\"phase-start_day\">On the start day</h3>",
        "<h3 id=\"phase-during\">During</h3>",
        "<h3 id=\"phase-after\">After</h3>",
    ]
    .iter()
    .map(|h| all.find(h).unwrap_or_else(|| panic!("{h}")))
    .collect();
    assert!(order.windows(2).all(|w| w[0] < w[1]), "{order:?}");
    assert_eq!(all.matches("Add task").count(), 4);
    for word in ["before", "start_day", "during", "after"] {
        let s = section(all, word);
        assert!(
            s.contains(&format!("aria-labelledby=\"phase-{word}\"")),
            "{word}"
        );
        assert!(s.contains("Add task"), "{word}");
    }
    // Rows in their section, newest first.
    let before = section(all, "before");
    for t in ["B-FIT", "B-ONSTART", "B-NODUE"] {
        assert!(before.contains(t), "{t}");
    }
    assert!(!before.contains("D-FIT") && !before.contains("A-FIT"));
    assert!(before.find("B-NODUE") < before.find("B-ONSTART"));
    let start_day = section(all, "start_day");
    assert!(start_day.contains("No tasks."), "{start_day}");
    assert!(!start_day.contains("<li"));
    let during = section(all, "during");
    assert!(during.contains("D-FIT") && during.contains("D-OUT"));
    let after = section(all, "after");
    assert!(after.contains("A-ONEND") && after.contains("A-FIT"));
    assert!(after.find("A-FIT") < after.find("A-ONEND"), "newest first");
    for s in [before, during, after] {
        assert!(!s.contains("No tasks."));
    }
    // Markers per row.
    let row = |area: &str, title: &str| -> String {
        let at = area.find(title).unwrap();
        let start = area[..at].rfind("<li").unwrap();
        let end = area[at..].find("</li>").unwrap() + at;
        area[start..end].to_owned()
    };
    let outside = "Due date outside this phase";
    assert!(!row(before, "B-FIT").contains("event-marker"));
    assert!(row(before, "B-ONSTART").contains(outside));
    assert!(row(before, "B-NODUE").contains("No due date"));
    assert!(!row(during, "D-FIT").contains("event-marker"));
    assert!(row(during, "D-OUT").contains(outside));
    assert!(row(after, "A-ONEND").contains(outside));
    assert!(!row(after, "A-FIT").contains("event-marker"));
    assert_eq!(all.matches("event-marker").count(), 4);
    // The create form: hidden event field, Phase select with four options.
    let hidden = tag_with(&html, "name=\"event\"").expect("hidden event field");
    assert_eq!(attr(hidden, "type"), Some("hidden"));
    assert_eq!(attr(hidden, "value"), Some(ev.as_str()));
    let select = tag_with(&html, "id=\"create-phase\"").expect("phase select");
    assert!(select.starts_with("select"), "{select}");
    assert_eq!(attr(select, "name"), Some("phase"));
    assert!(tag_with(&html, "for=\"create-phase\"").is_some(), "label");
    let options: Vec<&str> = tags(&html)
        .into_iter()
        .filter(|t| t.starts_with("option") && attr(t, "value").is_some())
        .filter_map(|t| attr(t, "value"))
        .filter(|v| ["before", "start_day", "during", "after"].contains(v))
        .collect();
    assert_eq!(options, ["before", "start_day", "during", "after"]);
    let chosen = tags(&html)
        .into_iter()
        .find(|t| t.starts_with("option") && t.contains("selected"))
        .expect("a selected option");
    assert_eq!(attr(chosen, "value"), Some("before"));
    // The prefilled due date is the day before the start.
    let due = tag_with(&html, "name=\"due_date\"").unwrap();
    assert_eq!(attr(due, "value"), Some("2026-12-09"));
}

/// Other views have no sections, no Phase select and no event field.
#[tokio::test]
async fn other_views_have_no_phase_controls() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let trip = insert_tag(&storage, "Trip").await;
    event(&storage, "Holiday", "2026-12-10", "2026-12-14", &trip, 1).await;
    let id = add(&storage, "t", None, None).await;
    link(&storage, id, &trip).await;
    let router = super::app(&storage);
    for path in [
        "/".to_owned(),
        "/?view=all".to_owned(),
        format!("/?view=tag:{trip}"),
    ] {
        let page = send(&router, Call::get(&path).session(&token)).await;
        let html = markup(&page.body);
        assert!(!html.contains("phase-section"), "{path}");
        assert!(!html.contains("create-phase"), "{path}");
        assert!(tag_with(&html, "name=\"event\"").is_none(), "{path}");
        assert!(!html.contains("event-marker"), "{path}");
    }
}

/// An event view without tasks shows four "No tasks." sections.
#[tokio::test]
async fn an_empty_event_view_shows_four_empty_sections() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let trip = insert_tag(&storage, "Trip").await;
    let ev = event(&storage, "Holiday", "2026-12-10", "2026-12-14", &trip, 1).await;
    let page = send(
        &super::app(&storage),
        Call::get(&format!("/?view=event:{ev}")).session(&token),
    )
    .await;
    let html = markup(&page.body);
    let all = sections(&html);
    assert_eq!(all.matches("No tasks.").count(), 4, "{all}");
    assert_eq!(all.matches("phase-section").count(), 4);
}

/// The 500-row cap applies to the whole sectioned view: 501 tasks in four phases
/// render 500 rows in all.
#[tokio::test]
async fn the_sectioned_view_renders_at_most_500_rows() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let trip = insert_tag(&storage, "Trip").await;
    let ev = event(&storage, "Holiday", "2026-12-10", "2026-12-14", &trip, 1).await;
    let (tag, event) = (trip.clone(), ev.clone());
    let make = move |i| {
        let phase = Phase::ALL[(i % 4) as usize];
        let phases = (phase != Phase::Before).then(|| (event.clone(), phase));
        Task {
            title: format!("seeded {i}"),
            tags: vec![tag.clone()],
            phases: phases.into_iter().collect(),
            ..Task::default()
        }
    };
    add_many(&storage, LIST_LIMIT as i64 + 1, make).await;

    let page = send(
        &super::app(&storage),
        Call::get(&format!("/?view=event:{ev}")).session(&token),
    )
    .await;
    assert_eq!(page.status, StatusCode::OK);
    let rendered = page
        .body
        .matches("<button type=\"button\" id=\"task-title-")
        .count();
    assert_eq!(rendered, LIST_LIMIT);
    let html = markup(&page.body);
    for word in ["before", "start_day", "during", "after"] {
        assert!(!section(&html, word).contains("No tasks."), "{word}");
    }
}

/// EV001-A2 with phases: hostile event names reach the detail as JSON data only;
/// the detail's label puts the name in a text node after "Phase in " (never an
/// attribute), and the select's id is built from the event handle only.
#[tokio::test]
async fn hostile_event_names_in_the_detail() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let trip = insert_tag(&storage, "Trip").await;
    let name = "<img src=x onerror=alert(1)>";
    let ev = event(&storage, name, "2026-12-10", "2026-12-14", &trip, 1).await;
    let task = add(&storage, "t", None, None).await;
    link(&storage, &task, &trip).await;
    let mut read = Call::post(GetTaskDetail::PATH, format!("task={task}"))
        .json()
        .session(&token);
    read.origin = None;
    let r = send(&super::app(&storage), read).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let detail: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(detail["events"][0]["name"], name);
    assert_eq!(detail["events"][0]["id"], ev.as_str());
    // The component's markup (rendered in the browser, which is not tested
    // automatically): the name is a child of
    // the label, the id comes from the handle.
    let source = include_str!("../../../pages/task_dialog.rs");
    let body = source
        .split("fn PhaseSelects")
        .nth(1)
        .expect("PhaseSelects component")
        .split("\n}\n")
        .next()
        .unwrap();
    assert!(
        body.contains("<label for=select_id.clone()>\"Phase in \"{name}</label>"),
        "label text"
    );
    assert!(body.contains("format!(\"detail-phase-{id}\")"));
    for unsafe_use in ["inner_html", "=name", "= name", "{name}\""] {
        assert!(!body.contains(unsafe_use), "{unsafe_use}");
    }
}
