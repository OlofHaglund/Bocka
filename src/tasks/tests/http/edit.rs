//! HTTP tests for editing tasks (TK004) and descriptions (TK005): the dialog
//! functions `get_task_detail`, `update_task_title`, `update_task_description` and
//! `update_task_dates` through the real router (session, Origin, status codes,
//! responses), and the rendering of rows and the dialog. The same session and
//! Origin checks are run for the tag and view functions here, so that every
//! state-changing dialog function is covered in one place.

use axum::http::{StatusCode, header};
use leptos::server_fn::ServerFn;
use sqlx::PgPool;

use super::{
    BAD_ORIGINS, Call, MALFORMED, api, enc, invalid_cookies, login,
    pages::{attr, markup, tag_with, tags},
    send, world,
};
use crate::tasks::{
    api::{GetTaskDetail, UpdateTaskDates, UpdateTaskDescription, UpdateTaskTitle},
    tag_api::{AddTaskTag, RemoveTaskTag, SearchTags},
    tests::{UNKNOWN, add, complete_at, insert_tag, link, snapshot},
    view_api::CreateView,
};

/// The body of a valid `create_view` call.
const VIEW_BODY: &str = "name=v&match_mode=all&tags=&start_from=&start_to=&due_from=2026-11-01&due_to=&window_basis=&window_days=";

/// Every state-changing dialog function with a valid body for task `h` and tag
/// handle `tag`: (path, body).
fn writes(h: &str, tag: &str) -> Vec<(&'static str, String)> {
    vec![
        (
            UpdateTaskTitle::PATH,
            format!("task={h}&title=changed+%23fresh"),
        ),
        (
            UpdateTaskDescription::PATH,
            format!("task={h}&description=changed"),
        ),
        (
            UpdateTaskDates::PATH,
            format!("task={h}&due_date=2026-12-01&start_date="),
        ),
        (AddTaskTag::PATH, format!("task={h}&name=fresh")),
        (RemoveTaskTag::PATH, format!("task={h}&tag={tag}")),
        (CreateView::PATH, VIEW_BODY.to_owned()),
    ]
}

/// TK004: `get_task_detail` returns the task as JSON with all fields, the answer is
/// `private, no-store`, and the saved values come back trimmed and normalised.
#[sqlx::test]
async fn detail_and_saved_values_are_returned_as_json(pool: PgPool) {
    let token = login(&pool).await;
    let (_, h) = add(&pool, "plain title", Some("2031-02-01"), Some("2031-01-01")).await;
    let router = super::app(&pool);
    let r = send(
        &router,
        api(GetTaskDetail::PATH, format!("task={h}"), &token),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.headers[header::CONTENT_TYPE], "application/json");
    assert_eq!(r.headers[header::CACHE_CONTROL], "private, no-store");
    for field in [
        "\"id\"",
        "\"title\":\"plain title\"",
        "\"description\":null",
        "\"due_date\":\"2031-02-01\"",
        "\"start_date\":\"2031-01-01\"",
        "\"tags\":[]",
        "\"completed\":false",
    ] {
        assert!(r.body.contains(field), "{field}: {}", r.body);
    }
    assert!(!r.body.contains("user_id"));
    // Saved values come back as stored.
    let r = send(
        &router,
        api(
            UpdateTaskTitle::PATH,
            format!("task={h}&title={}", enc("  padded  ")),
            &token,
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert!(r.body.contains("\"title\":\"padded\""), "{}", r.body);
    let r = send(
        &router,
        api(
            UpdateTaskDescription::PATH,
            format!("task={h}&description={}", enc("\r\n a\r\nb \n")),
            &token,
        ),
    )
    .await;
    assert!(r.body.contains("\"description\":\"a\\nb\""), "{}", r.body);
    let r = send(
        &router,
        api(
            UpdateTaskDates::PATH,
            format!("task={h}&due_date={}&start_date=", enc(" 2031-03-01 ")),
            &token,
        ),
    )
    .await;
    assert!(
        r.body.contains("\"due_date\":\"2031-03-01\"") && r.body.contains("\"start_date\":null"),
        "{}",
        r.body
    );
    let r = send(
        &router,
        api(
            UpdateTaskTitle::PATH,
            format!("task={h}&title=again+%23Work"),
            &token,
        ),
    )
    .await;
    assert!(
        r.body.contains("\"name\":\"Work\"") && r.body.contains("\"title\":\"again\""),
        "{}",
        r.body
    );
    // The task is the user's own: a completed one reports it.
    let (id, done) = add(&pool, "done", None, None).await;
    complete_at(&pool, id, "now").await;
    let r = send(
        &router,
        api(GetTaskDetail::PATH, format!("task={done}"), &token),
    )
    .await;
    assert!(r.body.contains("\"completed\":true"), "{}", r.body);
}

/// TK004-A3, TK005-A3, TA001-A8: without a valid session (no cookie, garbage,
/// replayed after logout, expired) the read functions answer 401 with no data.
#[sqlx::test]
async fn read_functions_without_a_session_are_401_with_no_data(pool: PgPool) {
    let (_, h) = add(&pool, "TOPSECRET-TITLE", None, None).await;
    insert_tag(&pool, "TOPSECRET-TAG").await;
    let cookies = invalid_cookies(&pool).await;
    let router = super::app(&pool);
    for cookie in cookies {
        for (path, body) in [
            (GetTaskDetail::PATH, format!("task={h}")),
            (SearchTags::PATH, "prefix=".to_owned()),
            (SearchTags::PATH, "prefix=top".to_owned()),
        ] {
            let mut call = Call::post(path, body).json();
            call.origin = None;
            if let Some(c) = &cookie {
                call = call.cookie(c.clone());
            }
            let r = send(&router, call).await;
            assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{path} {cookie:?}");
            assert_eq!(r.body, "ServerError|unauthenticated", "{path} {cookie:?}");
        }
    }
}

/// TK004-A3, TK005-A3, TA001-A8, VL002-A3: without a valid session every writing
/// dialog function answers 401 `unauthenticated` and changes nothing.
#[sqlx::test]
async fn writes_without_a_session_change_nothing(pool: PgPool) {
    let (id, h) = add(&pool, "original", None, None).await;
    let (tag_id, tag) = insert_tag(&pool, "T").await;
    link(&pool, id, tag_id).await;
    let cookies = invalid_cookies(&pool).await;
    let before = world(&pool).await;
    let router = super::app(&pool);
    for cookie in cookies {
        for (path, body) in writes(&h, &tag) {
            let mut call = Call::post(path, body).json();
            if let Some(c) = &cookie {
                call = call.cookie(c.clone());
            }
            let r = send(&router, call).await;
            assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{path} {cookie:?}");
            assert_eq!(r.body, "ServerError|unauthenticated", "{path} {cookie:?}");
        }
    }
    assert_eq!(world(&pool).await, before);
}

/// TK004-A2, TK005-A2, TA001-A7, VL002-A2: a foreign, `null` or missing `Origin`
/// gives status 403 `origin` on every writing dialog function and changes nothing.
#[sqlx::test]
async fn foreign_or_missing_origin_is_rejected(pool: PgPool) {
    let token = login(&pool).await;
    let (id, h) = add(&pool, "original", None, None).await;
    let (tag_id, tag) = insert_tag(&pool, "T").await;
    link(&pool, id, tag_id).await;
    let before = world(&pool).await;
    let router = super::app(&pool);
    for origin in BAD_ORIGINS {
        for (path, body) in writes(&h, &tag) {
            let r = send(&router, api(path, body, &token).origin(origin)).await;
            assert_eq!(r.status, StatusCode::FORBIDDEN, "{path} {origin:?}");
            assert_eq!(r.body, "ServerError|origin", "{path} {origin:?}");
        }
    }
    assert_eq!(world(&pool).await, before);
    // The matching origin is accepted.
    let r = send(
        &router,
        api(UpdateTaskTitle::PATH, format!("task={h}&title=ok"), &token),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
}

/// TK004, TK005: every task function with a valid UUID that no task has, also with
/// an extra `user_id` field, answers 404 `task_gone` with nothing returned, the
/// stored task is unchanged, and the answer equals that for a malformed handle.
#[sqlx::test]
async fn unknown_handle_is_404_task_gone_like_a_malformed_one(pool: PgPool) {
    let token = login(&pool).await;
    let (_, h) = add(&pool, "A-SECRET-TITLE", Some("2026-11-20"), None).await;
    crate::tasks::edit::update_description(&pool, &h, "A-SECRET-DESCRIPTION")
        .await
        .unwrap();
    let row = snapshot(&pool, &h).await;
    let before = world(&pool).await;
    let router = super::app(&pool);
    let calls = |task: &str, extra: &str| {
        vec![
            (GetTaskDetail::PATH, format!("task={task}{extra}")),
            (
                UpdateTaskTitle::PATH,
                format!("task={task}&title=hacked{extra}"),
            ),
            (
                UpdateTaskDescription::PATH,
                format!("task={task}&description=hacked{extra}"),
            ),
            (
                UpdateTaskDates::PATH,
                format!("task={task}&due_date=2026-12-24&start_date={extra}"),
            ),
            (AddTaskTag::PATH, format!("task={task}&name=hacked{extra}")),
            (
                RemoveTaskTag::PATH,
                format!("task={task}&tag={UNKNOWN}{extra}"),
            ),
        ]
    };
    for extra in ["", "&user_id=1", "&user_id=2", "&user_id=1&id=1"] {
        let unknown = calls(UNKNOWN, extra);
        let malformed = calls("not-a-handle", extra);
        for ((path, u_body), (_, m_body)) in unknown.into_iter().zip(malformed) {
            let u = send(&router, api(path, u_body, &token)).await;
            let m = send(&router, api(path, m_body, &token)).await;
            assert_eq!(u.status, StatusCode::NOT_FOUND, "{path}");
            assert_eq!(u.body, "ServerError|task_gone", "{path}");
            assert_eq!((u.status, &u.body), (m.status, &m.body), "{path}");
            assert!(!u.body.contains("SECRET"));
        }
    }
    assert_eq!(world(&pool).await, before);
    assert_eq!(snapshot(&pool, &h).await, row);
}

/// TK004-A8, TK005-A1: numbers, database ids and malformed handles are 404
/// `task_gone` on every task function with no 500 and no write; an uppercase own
/// handle works; an extra `user_id` field on an own task is ignored.
#[sqlx::test]
async fn database_ids_and_malformed_handles_are_404(pool: PgPool) {
    let token = login(&pool).await;
    let (id, h) = add(&pool, "mine", None, None).await;
    let before = world(&pool).await;
    let router = super::app(&pool);
    let db_id = id.to_string();
    for raw in [
        "1",
        db_id.as_str(),
        "",
        "x",
        "'; DROP TABLE tasks;--",
        &format!("{{{h}}}"),
        &format!("{h}\0"),
        &format!(" {h}"),
        &"9".repeat(5000),
    ] {
        for (path, extra) in [
            (GetTaskDetail::PATH, ""),
            (UpdateTaskTitle::PATH, "&title=x"),
            (UpdateTaskDescription::PATH, "&description=x"),
            (UpdateTaskDates::PATH, "&due_date=2026-12-01&start_date="),
            (AddTaskTag::PATH, "&name=x"),
            (RemoveTaskTag::PATH, &format!("&tag={UNKNOWN}")),
        ] {
            let r = send(
                &router,
                api(path, format!("task={}{extra}", enc(raw)), &token),
            )
            .await;
            assert_eq!(r.status, StatusCode::NOT_FOUND, "{path} {:?}", raw.len());
            assert_eq!(r.body, "ServerError|task_gone", "{path} {:?}", raw.len());
        }
    }
    assert_eq!(world(&pool).await, before);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM tasks")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 1, "the table survived");
    let upper = h.to_uppercase();
    let r = send(
        &router,
        api(
            UpdateTaskTitle::PATH,
            format!("task={upper}&title=renamed&user_id=999"),
            &token,
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(snapshot(&pool, &h).await.title, "renamed");
}

/// TK004-A5: invalid values give status 400 with the documented code and change
/// nothing; no 500.
#[sqlx::test]
async fn invalid_values_are_400_with_a_code_and_change_nothing(pool: PgPool) {
    let token = login(&pool).await;
    let (_, h) = add(&pool, "original", Some("2026-11-20"), Some("2026-11-10")).await;
    crate::tasks::edit::update_description(&pool, &h, "kept")
        .await
        .unwrap();
    let before = world(&pool).await;
    let router = super::app(&pool);
    let long_title = "x".repeat(201);
    let long_text = "x".repeat(2001);
    let cases: Vec<(&str, String, &str)> = vec![
        (
            UpdateTaskTitle::PATH,
            format!("task={h}&title="),
            "title_empty",
        ),
        (
            UpdateTaskTitle::PATH,
            format!("task={h}&title={}", enc("   ")),
            "title_empty",
        ),
        (
            UpdateTaskTitle::PATH,
            format!("task={h}&title={long_title}"),
            "title_long",
        ),
        (
            UpdateTaskTitle::PATH,
            format!("task={h}&title={}", enc("a\nb")),
            "title_chars",
        ),
        (
            UpdateTaskTitle::PATH,
            format!("task={h}&title={}", enc("a\0b")),
            "title_chars",
        ),
        (
            UpdateTaskTitle::PATH,
            format!("task={h}&title={}", enc("a\u{202E}b")),
            "title_chars",
        ),
        (
            UpdateTaskTitle::PATH,
            format!("task={h}&title={}", enc("#only")),
            "title_empty",
        ),
        (
            UpdateTaskTitle::PATH,
            format!("task={h}&title={}", enc(&format!("x #{}", "a".repeat(31)))),
            "tag_long",
        ),
        (
            UpdateTaskDescription::PATH,
            format!("task={h}&description={long_text}"),
            "description_long",
        ),
        (
            UpdateTaskDescription::PATH,
            format!("task={h}&description={}", enc("a\0b")),
            "description_chars",
        ),
        (
            UpdateTaskDescription::PATH,
            format!("task={h}&description={}", enc("a\u{202E}b")),
            "description_chars",
        ),
        (
            UpdateTaskDates::PATH,
            format!("task={h}&due_date=2026-02-30&start_date="),
            "date_invalid",
        ),
        (
            UpdateTaskDates::PATH,
            format!("task={h}&due_date=&start_date=2026-1-5"),
            "date_invalid",
        ),
        (
            UpdateTaskDates::PATH,
            format!("task={h}&due_date=1999-12-31&start_date="),
            "date_range",
        ),
        (
            UpdateTaskDates::PATH,
            format!("task={h}&due_date=2101-01-01&start_date="),
            "date_range",
        ),
        (
            UpdateTaskDates::PATH,
            format!("task={h}&due_date=2026-11-05&start_date=2026-11-10"),
            "date_order",
        ),
        (
            UpdateTaskDates::PATH,
            format!(
                "task={h}&due_date={}&start_date=",
                enc("\u{FF12}\u{FF10}\u{FF12}\u{FF16}-\u{FF11}\u{FF11}-\u{FF10}\u{FF18}")
            ),
            "date_invalid",
        ),
    ];
    for (path, body, code) in cases {
        let r = send(&router, api(path, body, &token)).await;
        assert_eq!(
            r.status,
            StatusCode::BAD_REQUEST,
            "{path} {code}: {}",
            r.body
        );
        assert_eq!(r.body, format!("ServerError|{code}"), "{path}");
    }
    assert_eq!(world(&pool).await, before);
}

/// TK005-A6: an error answer carries only the code, never the submitted text, and
/// no answer or redirect puts a description in a URL.
#[sqlx::test]
async fn error_answers_never_echo_the_text(pool: PgPool) {
    let token = login(&pool).await;
    let (_, h) = add(&pool, "t", None, None).await;
    let router = super::app(&pool);
    let secret = "PRIVATE-NOTE";
    let r = send(
        &router,
        api(
            UpdateTaskDescription::PATH,
            format!("task={h}&description={}", enc(&format!("{secret}\0"))),
            &token,
        ),
    )
    .await;
    assert_eq!(r.body, "ServerError|description_chars");
    assert!(r.headers.get(header::LOCATION).is_none());
    let r = send(
        &router,
        api(
            UpdateTaskTitle::PATH,
            format!("task={h}&title={}", enc(&format!("{secret}\nx"))),
            &token,
        ),
    )
    .await;
    assert_eq!(r.body, "ServerError|title_chars");
    assert!(!r.body.contains(secret));
}

/// TK005-A5, TK004-A8: a body over the limit (a 1 MB description, a 1 MB handle) is
/// a 400 with the fixed text and writes nothing.
#[sqlx::test]
async fn oversized_bodies_are_not_a_server_error(pool: PgPool) {
    let token = login(&pool).await;
    let (_, h) = add(&pool, "t", None, None).await;
    let before = world(&pool).await;
    let router = super::app(&pool);
    let big = "x".repeat(1 << 20);
    for (path, body) in [
        (
            UpdateTaskDescription::PATH,
            format!("task={h}&description={big}"),
        ),
        (UpdateTaskTitle::PATH, format!("task={h}&title={big}")),
        (GetTaskDetail::PATH, format!("task={big}")),
        (SearchTags::PATH, format!("prefix={big}")),
    ] {
        let r = send(&router, api(path, body, &token)).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{path}");
        assert_eq!(r.body, MALFORMED, "{path}");
    }
    assert_eq!(world(&pool).await, before);
}

/// TK005-A5: the same oversized bodies write nothing.
#[sqlx::test]
async fn oversized_bodies_write_nothing(pool: PgPool) {
    let token = login(&pool).await;
    let (_, h) = add(&pool, "t", None, None).await;
    let before = world(&pool).await;
    let router = super::app(&pool);
    let big = "x".repeat(1 << 20);
    for (path, body) in [
        (
            UpdateTaskDescription::PATH,
            format!("task={h}&description={big}"),
        ),
        (UpdateTaskTitle::PATH, format!("task={h}&title={big}")),
        (AddTaskTag::PATH, format!("task={h}&name={big}")),
    ] {
        let _ = send(&router, api(path, body, &token)).await;
    }
    assert_eq!(world(&pool).await, before);
    // Within the limit, a too-long description is a 400 with its code.
    let r = send(
        &router,
        api(
            UpdateTaskDescription::PATH,
            format!("task={h}&description={}", "x".repeat(8000)),
            &token,
        ),
    )
    .await;
    assert_eq!(r.body, "ServerError|description_long");
}

/// TK005-A5: the longest description in emoji (2000 characters, 24000 bytes when
/// percent-encoded) is saved unchanged; one character more is the function's own
/// error, not the body limit's.
#[sqlx::test]
async fn the_longest_emoji_description_is_saved(pool: PgPool) {
    let token = login(&pool).await;
    let (_, h) = add(&pool, "t", None, None).await;
    let router = super::app(&pool);
    let text = "\u{1F600}".repeat(2000);
    let body = format!("task={h}&description={}", enc(&text));
    assert!(body.len() > 24_000, "{}", body.len());
    let r = send(&router, api(UpdateTaskDescription::PATH, body, &token)).await;
    assert_eq!(r.status, StatusCode::OK, "{:.200}", r.body);
    let stored: Option<String> =
        sqlx::query_scalar("SELECT description FROM tasks WHERE public_id = $1::uuid")
            .bind(&h)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(stored.as_deref() == Some(text.as_str()), "text changed");
    let r = send(
        &router,
        api(
            UpdateTaskDescription::PATH,
            format!("task={h}&description={}", enc(&format!("{text}\u{1F600}"))),
            &token,
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert_eq!(r.body, "ServerError|description_long");
}

/// TK004-A7: the edit functions are not rate limited: 40 saves in a row all
/// succeed.
#[sqlx::test]
async fn edits_are_not_rate_limited(pool: PgPool) {
    let token = login(&pool).await;
    let (_, h) = add(&pool, "t", None, None).await;
    let router = super::app(&pool);
    for i in 0..40 {
        let r = send(
            &router,
            api(
                UpdateTaskTitle::PATH,
                format!("task={h}&title=title+{i}"),
                &token,
            ),
        )
        .await;
        assert_eq!(r.status, StatusCode::OK, "{i}: {}", r.body);
    }
    assert_eq!(snapshot(&pool, &h).await.title, "title 39");
}

/// TK005-A4, A6: description payloads are saved and returned as JSON strings; the
/// server-rendered page of any view contains no description text at all, so none
/// can become an element, an attribute or a link.
#[sqlx::test]
async fn description_text_is_never_in_the_page_html(pool: PgPool) {
    let token = login(&pool).await;
    let (_, h) = add(&pool, "task with description", None, None).await;
    let router = super::app(&pool);
    let payloads = [
        "</textarea><script>alert(1)</script>",
        "<img src=x onerror=alert(1)>",
        "\" autofocus onfocus=alert(1) x=\"",
        "[a](javascript:alert(1))",
        "<a href=\"javascript:alert(1)\">x</a>",
    ];
    for payload in payloads {
        let r = send(
            &router,
            api(
                UpdateTaskDescription::PATH,
                format!("task={h}&description={}", enc(payload)),
                &token,
            ),
        )
        .await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        assert_eq!(r.headers[header::CONTENT_TYPE], "application/json");
        // The text comes back as data inside a JSON string, quotes escaped.
        let json_text = payload.replace('"', "\\\"");
        assert!(r.body.contains(&json_text), "{}", r.body);
        let r = send(
            &router,
            api(GetTaskDetail::PATH, format!("task={h}"), &token),
        )
        .await;
        assert!(r.body.contains(&json_text), "{}", r.body);
        for path in [
            "/",
            "/?view=all",
            "/?view=tomorrow",
            "/?view=zzz&error=description_long",
        ] {
            let page = send(&router, Call::get(path).session(&token)).await;
            assert_eq!(page.status, StatusCode::OK);
            for needle in [
                "</textarea>",
                "onerror=alert",
                "javascript:alert",
                "autofocus onfocus",
                "alert(1)",
            ] {
                assert!(!page.body.contains(needle), "{path}: {needle}");
            }
            if path == "/?view=all" {
                assert!(page.body.contains("task with description"));
            }
        }
    }
}

/// TK004-A4: rows have the title as the text of a `<button type="button">`; the
/// checkbox's `aria-labelledby` is that button's id; the button and the row are in
/// no `<label>`; no title is in any attribute.
#[sqlx::test]
async fn rows_have_a_title_button_named_by_the_checkbox(pool: PgPool) {
    let token = login(&pool).await;
    let titles = [
        "plain",
        "<script>alert(1)</script>",
        "\" onfocus=alert(1) x=\"",
        "<img src=x onerror=alert(1)>",
    ];
    let mut handles = Vec::new();
    for t in titles {
        handles.push(add(&pool, t, None, None).await.1);
    }
    let (id, done) = add(&pool, "done row", None, None).await;
    complete_at(&pool, id, "now").await;
    handles.push(done);
    let page = send(&super::app(&pool), Call::get("/?view=all").session(&token)).await;
    let html = markup(&page.body);
    let list_start = html.find("<ol class=\"task-list\"").expect("task list");
    // Both lists; the dialogs come after them.
    let list = html[list_start..].split("<dialog").next().unwrap();
    assert!(!list.contains("<label"), "no label in the rows");
    for h in &handles {
        let id = format!("task-title-{h}");
        let button = tag_with(list, &format!("id=\"{id}\"")).expect("title button");
        assert!(
            button.starts_with("button ") && button.contains("type=\"button\""),
            "{button}"
        );
        let checkbox = tag_with(list, &format!("aria-labelledby=\"{id}\"")).expect("checkbox");
        assert!(checkbox.contains("type=\"checkbox\""), "{checkbox}");
    }
    for t in tags(list) {
        for needle in ["alert(1)", "onfocus", "onerror", "<script"] {
            assert!(!t.contains(needle), "title in a tag: {t}");
        }
        for name in ["aria-label", "title", "value", "alt", "placeholder"] {
            if let Some(v) = attr(t, name) {
                assert!(!titles.contains(&v), "{name}={v}");
            }
        }
    }
    assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
    assert!(html.contains("&lt;img src=x onerror=alert(1)&gt;"));
    assert!(!html.contains("<img src=x"));
    // The title button is not part of the checkbox's form fields: it has no name.
    assert!(
        !tag_with(list, "class=\"task-title")
            .unwrap()
            .contains("name=")
    );
}

/// TK004: the detail dialog is in the page markup with a close button and no Save
/// or Cancel button; no task handle is in the dialog or in any link; the dialog's
/// state is not in the URL (no handle in any `href`).
#[sqlx::test]
async fn dialog_has_no_save_or_cancel_and_no_handle(pool: PgPool) {
    let token = login(&pool).await;
    let (_, h) = add(&pool, "row", None, None).await;
    let page = send(&super::app(&pool), Call::get("/?view=all").session(&token)).await;
    let html = markup(&page.body);
    let start = html
        .find("<dialog aria-label=\"Task details\"")
        .expect("task dialog");
    let dialog = html[start..].split("</dialog>").next().unwrap();
    assert!(!dialog.contains(&h));
    for word in ["Save", "Cancel", "save", "cancel"] {
        assert!(!dialog.contains(word), "{word}");
    }
    let close = tag_with(dialog, "aria-label=\"Close\"").expect("close button");
    assert!(close.starts_with("button "), "{close}");
    for t in tags(&html) {
        if let Some(href) = attr(t, "href") {
            assert!(!href.contains(&h), "{href}");
        }
        if let Some(action) = attr(t, "action") {
            assert!(!action.contains(&h), "{action}");
        }
    }
}

/// TK005, TK002: the `list_tasks` answer has no description field and does not
/// change with the description's length.
#[sqlx::test]
async fn list_tasks_answer_does_not_depend_on_the_description(pool: PgPool) {
    use crate::tasks::api::ListTasks;
    let token = login(&pool).await;
    let (_, h) = add(&pool, "row", None, None).await;
    let router = super::app(&pool);
    let ask = || async {
        let mut call = Call::post(ListTasks::PATH, "view=all")
            .json()
            .session(&token);
        call.origin = None;
        send(&router, call).await
    };
    let before = ask().await;
    let r = send(
        &router,
        api(
            UpdateTaskDescription::PATH,
            format!("task={h}&description={}", "SECRET ".repeat(280)),
            &token,
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    let after = ask().await;
    assert_eq!(after.body, before.body);
    assert!(!after.body.contains("SECRET") && !after.body.to_lowercase().contains("description"));
}
