//! HTTP tests for requests the server-function framework cannot read (missing or
//! repeated field, wrong type, body over the limit): `design/conventions.md`,
//! "Malformed and oversized requests". Such a request is a 400 with one fixed text,
//! never repeats request data and writes nothing; every other answer is unchanged.

use crate::auth::tests::data::{UNKNOWN, add, world};
use crate::storage::file::Storage;
use axum::http::{StatusCode, header};
use leptos::server_fn::ServerFn;

use super::{BODY_LIMIT, Call, MALFORMED, Reply, api, change_stored, login, send};
use crate::{
    auth::api::Login,
    storage::WriteText as _,
    tasks::{
        api::{CreateTask, ListTasks, SetTaskCompleted, UpdateTaskTitle},
        tag_api::SearchTags,
    },
};

/// A word that stands for user-written text; no answer may contain it.
const SECRET: &str = "TOPSECRET";

/// The paths of all registered server functions.
fn all_paths() -> Vec<&'static str> {
    leptos::server_fn::axum::server_fn_paths()
        .map(|(path, _)| path)
        .collect()
}

/// Asserts the fixed 400 with the private cache header and no request data in any
/// header.
fn assert_malformed(reply: &Reply, label: &str) {
    assert_eq!(
        reply.status,
        StatusCode::BAD_REQUEST,
        "{label}: {:.100}",
        reply.body
    );
    assert_eq!(reply.body, MALFORMED, "{label}");
    assert_eq!(
        reply.headers[header::CACHE_CONTROL],
        "private, no-store",
        "{label}"
    );
    if let Some(length) = reply.headers.get(header::CONTENT_LENGTH) {
        assert_eq!(length, &MALFORMED.len().to_string(), "{label}");
    }
    assert!(
        !format!("{:?}", reply.headers).contains(SECRET),
        "{label}: {:?}",
        reply.headers
    );
}

/// A body over the limit is the fixed 400 on every registered server function (also
/// those without arguments), with and without a session, and writes nothing.
#[tokio::test]
async fn an_oversized_body_is_a_400_on_every_function() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    add(&storage, "keep", None, None).await;
    let before = world(&storage).await;
    let router = super::app(&storage);
    let big = format!("x={SECRET}{}", "a".repeat(BODY_LIMIT));
    let paths = all_paths();
    assert!(paths.len() > 30, "{paths:?}");
    for path in paths {
        let r = send(&router, api(path, big.clone(), &token)).await;
        assert_malformed(&r, path);
        let r = send(&router, Call::post(path, big.clone()).json()).await;
        assert_malformed(&r, path);
    }
    assert_eq!(world(&storage).await, before);
}

/// The limit itself: a body of exactly [`BODY_LIMIT`] bytes is read, one byte more is
/// refused.
#[tokio::test]
async fn the_limit_is_exact() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let router = super::app(&storage);
    let start = "view=all&pad=";
    let full = format!("{start}{}", "a".repeat(BODY_LIMIT - start.len()));
    let r = send(&router, api(ListTasks::PATH, full.clone(), &token)).await;
    assert_eq!(r.status, StatusCode::OK, "{:.100}", r.body);
    let r = send(&router, api(ListTasks::PATH, full + "a", &token)).await;
    assert_malformed(&r, "one byte over");
}

/// Missing, repeated, wrongly typed and nested fields: the fixed 400,
/// nothing of the request in the answer, nothing written. The long values check
/// that a long framework error text would not slip past the mapping.
#[tokio::test]
async fn unreadable_fields_are_a_400_that_repeats_nothing() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let h = add(&storage, "keep", None, None).await;
    let before = world(&storage).await;
    let router = super::app(&storage);
    let long = SECRET.repeat(100_000 / SECRET.len());
    let cases: Vec<(&str, String)> = vec![
        (UpdateTaskTitle::PATH, String::new()),
        (UpdateTaskTitle::PATH, format!("title={SECRET}")),
        (
            UpdateTaskTitle::PATH,
            format!("task={h}&title={SECRET}&title=x"),
        ),
        (UpdateTaskTitle::PATH, format!("task={h}&title[{SECRET}]=x")),
        (UpdateTaskTitle::PATH, format!("task={h}&title[{long}]=x")),
        (
            SetTaskCompleted::PATH,
            format!("task={h}&completed={SECRET}&view=all"),
        ),
        (
            SetTaskCompleted::PATH,
            format!("task={h}&completed={long}&view=all"),
        ),
        (
            SetTaskCompleted::PATH,
            format!("task={h}&completed=true&complete_subtasks={long}&view=all"),
        ),
        (CreateTask::PATH, format!("title={SECRET}")),
        (ListTasks::PATH, format!("view={SECRET}&view={SECRET}")),
        (Login::PATH, format!("username={SECRET}")),
    ];
    for (path, body) in cases {
        let r = send(&router, api(path, body.clone(), &token)).await;
        assert_malformed(&r, &format!("{path} {body:.90}"));
    }
    assert_eq!(world(&storage).await, before);
}

/// A function's own errors keep their status and code; a genuine internal error
/// stays a 500 with its own body (and no database text).
#[tokio::test]
async fn other_errors_are_unchanged() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let h = add(&storage, "keep", None, None).await;
    let before = world(&storage).await;
    let router = super::app(&storage);
    let title = |text: &str| format!("task={h}&title={}", super::enc(text));
    for (body, status, code) in [
        (title("a\u{7}b"), StatusCode::BAD_REQUEST, "title_chars"),
        (title(""), StatusCode::BAD_REQUEST, "title_empty"),
        (
            "task=x&title=Args|x".to_owned(),
            StatusCode::NOT_FOUND,
            "task_gone",
        ),
    ] {
        let r = send(&router, api(UpdateTaskTitle::PATH, body, &token)).await;
        assert_eq!(r.status, status, "{code}");
        assert_eq!(r.body, format!("ServerError|{code}"));
    }
    let r = send(
        &router,
        api(UpdateTaskTitle::PATH, title("x"), &token).origin(None),
    )
    .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    assert_eq!(r.body, "ServerError|origin");
    let r = send(&router, Call::post(SearchTags::PATH, "prefix=a").json()).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    assert_eq!(world(&storage).await, before);
    // A tag that can't be read: a real internal error.
    change_stored(&storage, |tx| tx.put_text("tags", UNKNOWN, SECRET)).await;
    let r = send(&router, api(SearchTags::PATH, "prefix=a", &token)).await;
    assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(r.body, "ServerError|server");
    assert_eq!(r.headers[header::CACHE_CONTROL], "private, no-store");
}

/// A plain HTML form post that cannot be read gives no 500 on any function: it is
/// redirected (or refused), without the request's text in the target, and writes
/// nothing.
#[tokio::test]
async fn unreadable_html_form_posts_give_no_500() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let h = add(&storage, "keep", None, None).await;
    let before = world(&storage).await;
    let router = super::app(&storage);
    let big = format!("x={SECRET}{}", "a".repeat(BODY_LIMIT));
    let mut cases: Vec<(&str, String)> =
        all_paths().into_iter().map(|p| (p, big.clone())).collect();
    cases.extend([
        (CreateTask::PATH, format!("title={SECRET}")),
        (
            CreateTask::PATH,
            format!("title={SECRET}&title=u&due_date=&start_date=&view=all"),
        ),
        (
            SetTaskCompleted::PATH,
            format!("task={h}&completed={SECRET}&view=all"),
        ),
        (Login::PATH, String::new()),
    ]);
    for (path, body) in cases {
        let r = send(&router, Call::post(path, body).session(&token)).await;
        assert!(
            r.status.is_redirection() || r.status.is_client_error(),
            "{path}: {}",
            r.status
        );
        assert!(!r.location().contains(SECRET), "{path}: {}", r.location());
        assert_eq!(r.headers[header::CACHE_CONTROL], "private, no-store");
    }
    assert_eq!(world(&storage).await, before);
}
