//! HTTP tests for the actions "Change the title" and "Notify my devices" (TK014):
//! saving them and the codes of wrong ones through the real router, and that a new title
//! is only text in the page. The rules are tested in `tests/more_actions.rs`.

use crate::auth::tests::data::{add, finish_timers, look};
use crate::storage::file::Storage;
use axum::http::StatusCode;
use leptos::server_fn::ServerFn;
use serde_json::{Value, json};

use super::{Call, api, enc, login, send};
use crate::tasks::{action_api::SaveTaskActions, api::SetTaskCompleted, timer_api::StartTimer};
use crate::{background::end_timers, clock};

/// TK014-A3, A5: the answer has the saved actions; a wrong one is 400 with only its code
/// and changes nothing. After the timer the page shows the hostile title as text.
#[tokio::test]
async fn the_types_over_http() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let task = add(&storage, "Wash", None, None).await;
    let router = super::app(&storage);
    let save = async |actions: &str| {
        let body = format!("task={task}&trigger=timer_ended&actions={}", enc(actions));
        send(&router, api(SaveTaskActions::PATH, body, &token)).await
    };
    let hostile = "<img src=x onerror=alert(1)>";
    let r = save(&format!("change_title\t\t{hostile}\nnotify\t\t")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let detail: Value = serde_json::from_str(&r.body).unwrap();
    let want = json!([
        {"kind": "change_title", "text": hostile, "days": null},
        {"kind": "notify", "text": "", "days": null},
    ]);
    assert_eq!(
        (&detail["timer_actions"], &detail["actions"]),
        (&want, &json!([]))
    );
    for (actions, code) in [
        ("change_title\t\tSECRET #SECRET", "action_tag"),
        ("change_title\t1\tSECRET", "action_invalid"),
        ("notify\t\tSECRET", "action_invalid"),
    ] {
        let r = save(actions).await;
        assert_eq!(
            (r.status, r.body),
            (StatusCode::BAD_REQUEST, format!("ServerError|{code}"))
        );
    }
    let body = format!("task={task}&minutes=1");
    send(&router, api(StartTimer::PATH, body, &token)).await;
    finish_timers(&storage).await;
    assert_eq!(end_timers(&storage, clock::now()).await.unwrap(), 1);
    let page = send(&router, Call::get("/?view=all").session(&token)).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("&lt;img src=x onerror=alert(1)&gt;"));
    assert!(!page.body.contains(hostile));
    // A check over HTTP queues a notification with the title of now.
    save("").await;
    let body = format!(
        "task={task}&trigger=completed&actions={}",
        enc("notify\t\t")
    );
    send(&router, api(SaveTaskActions::PATH, body, &token)).await;
    let body = format!("task={task}&completed=true&view=all&due_date=");
    let r = send(&router, api(SetTaskCompleted::PATH, body, &token)).await;
    assert!(
        r.status.is_success() || r.status.is_redirection(),
        "{}",
        r.body
    );
    let waiting: Vec<(String, String)> = look(&storage, |book| {
        let waiting = book.notifications.iter();
        waiting
            .map(|(_, sent)| (sent.title.clone(), sent.body.clone()))
            .collect()
    })
    .await;
    assert_eq!(waiting, [(hostile.to_owned(), "Checked".to_owned())]);
}
