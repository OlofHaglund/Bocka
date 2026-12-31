//! Tests for APP001 backup, APP002 restore, APP003 change password on the settings
//! page and APP004 logout, written from `user-stories/APP00*.md`,
//! `design/settings.md` and `design/backup-format.md`. The HTTP tests call the real
//! router in-process (the harness merges `backup::router`).
//!
//! This file holds the shared helpers and the rich fixture. Tests by subject:
//! [`export`] (download, headers, secrets, round trip, links), [`restore`] (order of
//! checks, hostile files, rollback, reminders, what is kept) and [`settings`] (the
//! page, change password, logout).

mod actions;
mod completed;
mod edit_event;
mod edit_tags;
mod export;
mod instant;
mod more_actions;
mod order;
mod phases;
mod pins;
mod restore;
mod settings;
mod sub_tags;
mod subtasks;
mod template_subtasks;
mod templates;
mod timers;

use crate::storage::file::Storage;
use axum::{
    Router,
    body::Body,
    extract::ConnectInfo,
    http::{Request, header},
};
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::{
    auth::{
        instance::OWNER,
        service,
        session::SESSIONS,
        tests::{
            data,
            harness::{Call, HOST, REQUEST_TIMEOUT, Reply, send, state_of, stored_texts},
        },
        throttle::FAILURES,
    },
    clock::{self, SECOND},
    reminders::{keys::KEYS, store::SUBSCRIPTIONS},
    storage::Read as _,
    tasks::template_api::TemplateList,
};

/// The owner's password.
pub(super) const PASSWORD: &str = "correct horse battery";
/// A password that is well-formed but wrong.
pub(super) const WRONG: &str = "wrong horse battery!!";
/// The peer address of the harness's default calls (the client IP of throttling).
pub(super) const PEER_IP: &str = "203.0.113.7";

/// A set-up instance and its router; returns the router and the first session's token.
pub(super) async fn owner(storage: &Storage) -> (Router, String) {
    let state = state_of(storage);
    let token = service::setup(&state, PASSWORD, PASSWORD, "203.0.113.5", None)
        .await
        .unwrap()
        .token;
    (crate::auth::tests::harness::app(storage), token)
}

/// The id of record number `n` in the fixtures.
pub(super) fn id(n: u32) -> String {
    format!("00000000-0000-4000-8000-{n:012}")
}

/// A `GET /settings/backup.json` with the session `token`.
pub(super) async fn download(router: &Router, token: Option<&str>) -> Reply {
    let mut call = Call::get("/settings/backup.json");
    if let Some(token) = token {
        call = call.session(token);
    }
    send(router, call).await
}

/// The export as JSON without `exported_at` (the only field that changes).
pub(super) async fn exported(router: &Router, token: &str) -> Value {
    let reply = download(router, Some(token)).await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    let mut value: Value = serde_json::from_str(&reply.body).unwrap();
    value.as_object_mut().unwrap().remove("exported_at");
    value
}

/// How a restore request is built.
pub(super) struct Restore<'a> {
    /// The session cookie token.
    pub token: Option<&'a str>,
    /// The `Origin` header.
    pub origin: Option<&'a str>,
    /// The `file` field; `None` leaves the field out.
    pub file: Option<Vec<u8>>,
    /// The `password` field; `None` leaves the field out.
    pub password: Option<&'a str>,
    /// Put the file before the password in the form.
    pub file_first: bool,
}

impl<'a> Restore<'a> {
    /// A valid request (own origin, the right password) for `file`.
    pub fn new(token: &'a str, file: impl Into<Vec<u8>>) -> Self {
        Restore {
            token: Some(token),
            origin: Some("http://app.test"),
            file: Some(file.into()),
            password: Some(PASSWORD),
            file_first: false,
        }
    }
}

/// Posts a multipart restore form through the router.
pub(super) async fn restore(router: &Router, r: Restore<'_>) -> Reply {
    const BOUNDARY: &str = "XtestboundaryX";
    let mut file_part = Vec::new();
    if let Some(file) = &r.file {
        file_part.extend_from_slice(
            format!(
                "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"b.json\"\r\nContent-Type: application/json\r\n\r\n"
            )
            .as_bytes(),
        );
        file_part.extend_from_slice(file);
        file_part.extend_from_slice(b"\r\n");
    }
    let mut password_part = Vec::new();
    if let Some(password) = r.password {
        password_part.extend_from_slice(
            format!(
                "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"password\"\r\n\r\n{password}\r\n"
            )
            .as_bytes(),
        );
    }
    let mut body = Vec::new();
    if r.file_first {
        body.extend(file_part);
        body.extend(password_part);
    } else {
        body.extend(password_part);
        body.extend(file_part);
    }
    body.extend_from_slice(format!("--{BOUNDARY}--\r\n").as_bytes());
    let mut req = Request::builder()
        .method("POST")
        .uri("/settings/restore")
        .header(header::HOST, HOST)
        .header(header::ACCEPT, "text/html")
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={BOUNDARY}"),
        );
    if let Some(token) = r.token {
        req = req.header(header::COOKIE, format!("session={token}"));
    }
    if let Some(origin) = r.origin {
        req = req.header(header::ORIGIN, origin);
    }
    let mut req = req.body(Body::from(body)).unwrap();
    req.extensions_mut().insert(ConnectInfo(
        format!("{PEER_IP}:4000")
            .parse::<std::net::SocketAddr>()
            .unwrap(),
    ));
    let exchange = async {
        let response = router.clone().oneshot(req).await.unwrap();
        let (parts, body) = response.into_parts();
        let bytes = axum::body::to_bytes(body, usize::MAX).await.unwrap();
        Reply {
            status: parts.status,
            headers: parts.headers,
            body: String::from_utf8_lossy(&bytes).into_owned(),
        }
    };
    tokio::time::timeout(REQUEST_TIMEOUT, exchange)
        .await
        .expect("HANG: restore")
}

/// The error code of a redirect to `/settings?error=<code>`, or the whole location.
pub(super) fn error_code(reply: &Reply) -> String {
    assert!(
        reply.status.is_redirection(),
        "not a redirect: {} {}",
        reply.status,
        reply.body
    );
    reply
        .location()
        .strip_prefix("/settings?error=")
        .unwrap_or(reply.location())
        .to_owned()
}

/// Number of recorded login failures from any IP.
pub(super) async fn failures(storage: &Storage) -> usize {
    let all = storage.read(|tx| tx.all(&FAILURES)).await.unwrap();
    all.iter().map(|(_, times)| times.len()).sum()
}

/// Everything restore must leave alone: password hash, sessions, push subscriptions,
/// VAPID keys and time zone.
pub(super) async fn kept(storage: &Storage) -> String {
    let keys = stored_texts(storage, &KEYS).await;
    let zone = stored_zone(storage).await;
    let password = stored_texts(storage, &OWNER).await;
    let sessions = stored_texts(storage, &SESSIONS).await;
    let subs = stored_texts(storage, &SUBSCRIPTIONS).await;
    assert_eq!(password.len(), 1, "the password is stored");
    assert!(!sessions.is_empty(), "a session is stored");
    format!("{keys:?} {zone:?} {password:?} {sessions:?} {subs:?}")
}

/// The time zone the owner was in last.
pub(super) async fn stored_zone(storage: &Storage) -> Option<String> {
    data::look(storage, |book| book.settings().time_zone).await
}

/// Stores the time zone of the owner.
pub(super) async fn set_zone(storage: &Storage, zone: &str) {
    let zone = zone.to_owned();
    data::change(storage, move |book| book.remember_zone(&zone)).await;
}

/// The templates as the app shows them.
pub(super) async fn templates_of(storage: &Storage) -> TemplateList {
    data::look(storage, |book| book.templates()).await
}

/// Creates a task from the task template `handle`; returns its handle.
pub(super) async fn use_template(storage: &Storage, handle: &str) -> String {
    data::change_at(storage, clock::now() / SECOND, |book, now| {
        book.create_task_from_template(handle, now).unwrap()
    })
    .await
}

/// The stored password hash of a set-up instance.
pub(super) async fn password_hash(storage: &Storage) -> String {
    let hash = storage.read(crate::auth::instance::password_hash).await;
    hash.unwrap().expect("a password is stored")
}

/// Sets one field of a JSON object.
pub(super) fn set(value: &mut Value, key: &str, to: Value) {
    value.as_object_mut().unwrap().insert(key.to_owned(), to);
}

/// A complete task record (all fields, `null` where empty).
pub(super) fn task(n: u32, title: &str) -> Value {
    json!({
        "id": id(100 + n), "title": title, "description": null, "due_date": null,
        "start_date": null, "remind_at": null, "created_at": "2026-01-01T10:00:00Z",
        "completed_at": null, "last_completed_at": null, "tags": [], "recurrence": null
    })
}

/// A complete recurrence record.
pub(super) fn rule(
    kind: &str,
    n: Option<i64>,
    unit: Option<&str>,
    weekday: Option<i64>,
    month: Option<i64>,
    day: Option<i64>,
    anchor: &str,
) -> Value {
    json!({
        "kind": kind, "n": n, "unit": unit, "weekday": weekday, "month": month, "day": day,
        "anchor": anchor, "active": true, "prev_due_date": null, "prev_start_date": null
    })
}

/// A complete tag record.
pub(super) fn tag(n: u32, name: &str) -> Value {
    json!({ "id": id(n), "name": name, "created_at": "2026-01-0{}T08:00:00.123456Z".replace("{}", &n.to_string()) })
}

/// A complete view record with no conditions; set the wanted ones.
pub(super) fn view(n: u32, name: &str) -> Value {
    json!({
        "id": id(300 + n), "name": name, "match_mode": "all", "start_from": null,
        "start_to": null, "due_from": null, "due_to": null, "window_basis": null,
        "window_days": null, "tags": [], "created_at": "2026-02-01T09:00:00Z"
    })
}

/// A backup file around the given lists.
pub(super) fn file(
    tags: Vec<Value>,
    tasks: Vec<Value>,
    views: Vec<Value>,
    events: Vec<Value>,
) -> Value {
    json!({
        "format": "bocka-backup", "version": 1, "exported_at": "2026-11-14T18:00:00Z",
        "app_version": "0.0.1", "time_zone": "Europe/Stockholm",
        "tags": tags, "tasks": tasks, "views": views, "events": events
    })
}

/// A small valid file: one tag, one task.
pub(super) fn small() -> Value {
    let mut t = task(1, "small task");
    set(&mut t, "tags", json!([id(1)]));
    file(vec![tag(1, "Small")], vec![t], vec![], vec![])
}

/// The rich fixture: every recurrence kind (incl. an ended rule on a completed
/// task, undo dates, a recurring task checked today), reminders, completed tasks,
/// views of every condition type and events with tags and pauses.
pub(super) fn rich() -> Value {
    let tags = vec![
        tag(1, "Work"),
        tag(2, "Home"),
        tag(3, "Urgent"),
        tag(4, "Trip"),
    ];
    let mut tasks = Vec::new();
    let mut t = task(1, "Weekly report");
    set(&mut t, "due_date", json!("2026-11-16"));
    set(&mut t, "remind_at", json!("07:00"));
    set(&mut t, "tags", json!([id(1)]));
    set(
        &mut t,
        "recurrence",
        rule("weekly", None, None, Some(1), None, None, "2026-11-16"),
    );
    tasks.push(t);
    let mut t = task(2, "Pay rent");
    set(&mut t, "due_date", json!("2026-11-30"));
    set(
        &mut t,
        "recurrence",
        rule(
            "monthly_day",
            None,
            None,
            None,
            None,
            Some(31),
            "2026-11-30",
        ),
    );
    tasks.push(t);
    let mut t = task(3, "Monthly review");
    set(&mut t, "due_date", json!("2026-12-01"));
    set(
        &mut t,
        "recurrence",
        rule("monthly_first", None, None, None, None, None, "2026-12-01"),
    );
    tasks.push(t);
    let mut t = task(4, "Month end close");
    set(&mut t, "due_date", json!("2026-11-30"));
    set(
        &mut t,
        "recurrence",
        rule("monthly_last", None, None, None, None, None, "2026-11-30"),
    );
    tasks.push(t);
    let mut t = task(5, "Leap day party");
    set(&mut t, "due_date", json!("2028-02-29"));
    set(
        &mut t,
        "recurrence",
        rule("yearly", None, None, None, Some(2), Some(29), "2028-02-29"),
    );
    tasks.push(t);
    let mut t = task(6, "Water plants");
    set(&mut t, "due_date", json!("2026-11-20"));
    set(&mut t, "start_date", json!("2026-11-18"));
    set(&mut t, "remind_at", json!("18:30"));
    set(&mut t, "last_completed_at", json!("2026-11-06T12:00:00.5Z"));
    set(&mut t, "tags", json!([id(2), id(3)]));
    let mut r = rule(
        "interval",
        Some(2),
        Some("week"),
        None,
        None,
        None,
        "2026-11-06",
    );
    set(&mut r, "prev_due_date", json!("2026-11-06"));
    set(&mut r, "prev_start_date", json!("2026-11-04"));
    set(&mut t, "recurrence", r);
    tasks.push(t);
    let mut t = task(7, "Call mum");
    set(&mut t, "due_date", json!("2026-11-23"));
    set(&mut t, "completed_at", json!("2026-11-13T09:15:00Z"));
    set(&mut t, "last_completed_at", json!("2026-11-13T09:15:00Z"));
    set(
        &mut t,
        "recurrence",
        rule(
            "after_done",
            Some(3),
            Some("day"),
            None,
            None,
            None,
            "2026-11-13",
        ),
    );
    tasks.push(t);
    let mut t = task(8, "Ended rule");
    set(&mut t, "due_date", json!("2100-12-31"));
    set(&mut t, "completed_at", json!("2026-10-01T10:00:00Z"));
    let mut r = rule(
        "interval",
        Some(1),
        Some("month"),
        None,
        None,
        None,
        "2100-11-30",
    );
    set(&mut r, "active", json!(false));
    set(&mut r, "prev_due_date", json!("2100-11-30"));
    set(&mut t, "recurrence", r);
    tasks.push(t);
    let mut t = task(9, "Old done");
    set(&mut t, "description", json!("It was\ndone."));
    set(&mut t, "completed_at", json!("2026-09-01T10:00:00Z"));
    tasks.push(t);
    let mut t = task(10, "Plain with everything");
    set(&mut t, "description", json!("Some text"));
    set(&mut t, "due_date", json!("2026-11-25"));
    set(&mut t, "start_date", json!("2026-11-20"));
    set(&mut t, "tags", json!([id(1), id(2), id(3)]));
    tasks.push(t);
    tasks.push(task(11, "No dates"));
    let mut v1 = view(1, "Work and home");
    set(&mut v1, "tags", json!([id(1), id(2)]));
    let mut v2 = view(2, "Any urgent");
    set(&mut v2, "match_mode", json!("any"));
    set(&mut v2, "tags", json!([id(3)]));
    let mut v3 = view(3, "Start range");
    set(&mut v3, "start_from", json!("2026-11-01"));
    set(&mut v3, "start_to", json!("2026-11-30"));
    let mut v4 = view(4, "Due range");
    set(&mut v4, "due_from", json!("2026-12-01"));
    let mut v5 = view(5, "Next week");
    set(&mut v5, "window_basis", json!("due"));
    set(&mut v5, "window_days", json!(7));
    let mut v6 = view(6, "Starting soon");
    set(&mut v6, "match_mode", json!("any"));
    set(&mut v6, "window_basis", json!("start"));
    set(&mut v6, "window_days", json!(30));
    set(&mut v6, "tags", json!([id(1)]));
    let event = |n: u32, name: &str, tags: Value, pauses: Value| {
        json!({
            "id": id(400 + n), "name": name, "start_date": "2026-12-20",
            "end_date": "2027-01-02", "tags": tags, "pauses": pauses,
            "created_at": "2026-03-01T09:00:00Z"
        })
    };
    let events = vec![
        event(1, "Vacation", json!([id(4)]), json!([id(101), id(102)])),
        event(2, "Conference", json!([id(1), id(3)]), json!([])),
    ];
    file(tags, tasks, vec![v1, v2, v3, v4, v5, v6], events)
}

/// The bytes of a JSON value.
pub(super) fn bytes(value: &Value) -> Vec<u8> {
    serde_json::to_vec(value).unwrap()
}
