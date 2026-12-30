//! HTTP tests for events and event templates that pause all 500 active tasks (EV001,
//! EV002, EV003): the requests stay under the body limit. The rules and dates are in
//! `../many_pauses.rs`.

use crate::auth::tests::data::{insert_tag, seed_mondays};
use crate::storage::file::Storage;
use axum::http::StatusCode;
use leptos::server_fn::ServerFn;

use super::{BODY_LIMIT, Call, api, login, pages::markup, send};
use crate::tasks::{
    api::EventLink,
    event_api::{CreateEvent, UpdateEvent},
    template_api::{EventTemplate, ListTemplates, SaveEventTemplate, TemplateList},
};

/// Encodes a form value as the app in the browser does (`serde_qs`): letters, digits and
/// `*-._` stay, a space is `+`. The sizes in these tests are therefore the real ones.
fn form_enc(raw: &str) -> String {
    raw.bytes()
        .map(|b| match b {
            b' ' => "+".to_owned(),
            b'*' | b'-' | b'.' | b'_' => (b as char).to_string(),
            _ if b.is_ascii_alphanumeric() => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// A form body of these fields.
fn body(fields: &[(&str, &str)]) -> String {
    let pairs: Vec<String> = fields
        .iter()
        .map(|(name, value)| format!("{name}={}", form_enc(value)))
        .collect();
    pairs.join("&")
}

/// Sends a dialog call that must succeed, and prints its size; returns the JSON answer.
async fn ok(router: &axum::Router, token: &str, path: &str, body: String) -> String {
    println!("{path}: {} of {BODY_LIMIT} bytes", body.len());
    let r = send(router, api(path, body, token)).await;
    assert_eq!(r.status, StatusCode::OK, "{path}: {:.200}", r.body);
    r.body
}

/// EV001, EV003: an event with 500 paused tasks is created and edited in one request each,
/// and its page shows the number.
#[tokio::test]
async fn an_event_with_500_pauses_fits_in_one_request() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let tag = insert_tag(&storage, "T").await;
    let pauses = seed_mondays(&storage, 500).await.join(" ");
    let router = super::app(&storage);
    let mut fields = vec![
        ("name", "Trip"),
        ("start_date", "2090-11-09"),
        ("end_date", "2090-11-15"),
        ("tags", &*tag),
        ("pauses", &*pauses),
    ];
    let made = ok(&router, &token, CreateEvent::PATH, body(&fields)).await;
    let made: EventLink = serde_json::from_str(&made).unwrap();
    assert_eq!(made.paused, 500);
    fields[0].1 = "Longer trip";
    fields.push(("event", &made.id));
    let edited = ok(&router, &token, UpdateEvent::PATH, body(&fields)).await;
    let edited: EventLink = serde_json::from_str(&edited).unwrap();
    assert_eq!((&*edited.name, edited.paused), ("Longer trip", 500));
    let path = format!("/?view=event:{}", made.id);
    let page = send(&router, Call::get(&path).session(&token)).await;
    assert!(markup(&page.body).contains("500 tasks paused"));
}

/// EV002: an event template with 500 paused tasks and 50 lines of 200 characters of
/// ordinary Swedish text is saved in one request and listed; without the lines (there is
/// no room for more active tasks) it is used, and the event pauses all 500.
#[tokio::test]
async fn an_event_template_with_500_pauses_is_saved_listed_and_used() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let tag = insert_tag(&storage, "T").await;
    let mut tasks = seed_mondays(&storage, 500).await;
    let pauses = tasks.join(" ");
    tasks.sort();
    let router = super::app(&storage);
    let text: String = "Packa kläder åt små barn, köp smörgåsar på vägen och lås dörren. "
        .chars()
        .cycle()
        .take(199)
        .chain(['ö'])
        .collect();
    let lines = vec![format!("start_day\t0\t{text}"); 50].join("\n");
    let template = |id: &str, lines: &str| {
        body(&[
            ("id", id),
            ("name", "Trip"),
            ("length_days", "7"),
            ("tags", &tag),
            ("pauses", &pauses),
            ("tasks", lines),
        ])
    };
    let saved = ok(
        &router,
        &token,
        SaveEventTemplate::PATH,
        template("", &lines),
    )
    .await;
    let saved: EventTemplate = serde_json::from_str(&saved).unwrap();
    for lines in [&*lines, ""] {
        ok(
            &router,
            &token,
            SaveEventTemplate::PATH,
            template(&saved.id, lines),
        )
        .await;
        let list = ok(&router, &token, ListTemplates::PATH, String::new()).await;
        let mut list: TemplateList = serde_json::from_str(&list).unwrap();
        let got = &mut list.events[0];
        got.pauses.sort();
        assert_eq!(got.pauses, tasks);
        assert_eq!(got.tasks.len(), if lines.is_empty() { 0 } else { 50 });
        assert!(got.tasks.iter().all(|line| line.text == text));
    }
    let event = body(&[
        ("name", "Trip"),
        ("start_date", "2090-11-09"),
        ("end_date", "2090-11-15"),
        ("tags", &tag),
        ("pauses", &pauses),
        ("template", &saved.id),
    ]);
    let made = ok(&router, &token, CreateEvent::PATH, event).await;
    let made: EventLink = serde_json::from_str(&made).unwrap();
    assert_eq!(made.paused, 500);
}
