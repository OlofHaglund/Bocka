//! HTTP tests for subtasks in templates (TK015): the `subtasks` field of
//! `save_task_template` and the `sub` lines of `save_event_template` through the
//! real router (status and error codes, JSON), the TK008/EV002 guards with subtask
//! payloads (TK015-A4: Origin, session, nothing written), and the Templates page.
//! Database rules are in `../template_subtasks.rs`.

use axum::http::StatusCode;
use leptos::server_fn::ServerFn;
use sqlx::PgPool;

use super::{
    BAD_ORIGINS, Call, api, enc, invalid_cookies, login, pages::markup, redirects_to, send, world,
};
use crate::tasks::{
    event_api::CreateEvent,
    template_api::{
        CreateTaskFromTemplate, SaveEventAsTemplate, SaveEventTemplate, SaveTaskAsTemplate,
        SaveTaskTemplate,
    },
    template_store as ts,
    templates::{EventTemplateForm, TaskTemplateForm},
    tests::{NOW, add, insert_tag, link},
};

/// [`world`] plus the template tables with their subtask rows and the events.
async fn sub_world(pool: &PgPool) -> String {
    let texts: Vec<(String, f64)> = sqlx::query_as(
        "SELECT text, extract(epoch FROM updated_at)::float8 FROM task_templates ORDER BY id",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    let subs: Vec<(i64, i32, String)> = sqlx::query_as(
        "SELECT template_id, position, text FROM task_template_subtasks
          ORDER BY template_id, position",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    let lines: Vec<(i64, i32, String, bool)> = sqlx::query_as(
        "SELECT template_id, position, text, subtask FROM event_template_tasks
          ORDER BY template_id, position",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    let parents: Vec<(i64, Option<i64>)> =
        sqlx::query_as("SELECT id, parent_id FROM tasks ORDER BY id")
            .fetch_all(pool)
            .await
            .unwrap();
    let c: (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM event_templates), (SELECT count(*) FROM events)",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    format!(
        "{} {texts:?} {subs:?} {lines:?} {parents:?} {c:?}",
        world(pool).await
    )
}

/// The body of `save_task_template` with subtasks.
fn tt_body(id: &str, text: &str, subtasks: &str) -> String {
    format!(
        "id={}&text={}&description=&due_offset=&start_offset=&subtasks={}",
        enc(id),
        enc(text),
        enc(subtasks)
    )
}

/// The body of `save_event_template`.
fn et_body(id: &str, name: &str, tag: &str, lines: &str) -> String {
    format!(
        "id={}&name={}&length_days=3&tags={}&pauses=&tasks={}",
        enc(id),
        enc(name),
        enc(tag),
        enc(lines)
    )
}

/// A task template with subtasks, saved directly; returns its handle.
async fn task_template(pool: &PgPool, text: &str, subtasks: &str) -> String {
    ts::save_task_template(
        pool,
        "",
        &TaskTemplateForm {
            text,
            subtasks,
            ..Default::default()
        },
        Some(NOW - 100_000),
    )
    .await
    .unwrap()
    .id
}

/// An event template saved directly; returns its handle.
async fn event_template(pool: &PgPool, name: &str, tag: &str, lines: &str) -> String {
    ts::save_event_template(
        pool,
        "",
        &EventTemplateForm {
            name,
            length: "3",
            tags: tag,
            pauses: "",
            tasks: lines,
        },
        Some(NOW - 99_000),
    )
    .await
    .unwrap()
    .id
}

/// TK015: `save_task_template` stores the `subtasks` field (one per line) and
/// returns it; without the field (an older page) the template has none; every bad
/// value is 400 with its code only and writes nothing.
#[sqlx::test]
async fn save_task_template_with_subtasks_over_http(pool: PgPool) {
    let token = login(&pool).await;
    let router = super::app(&pool);
    let r = send(
        &router,
        api(
            SaveTaskTemplate::PATH,
            tt_body("", "Clean", "Kitchen #wet\n<b>Bath</b>"),
            &token,
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let body: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(
        body["subtasks"],
        serde_json::json!(["Kitchen #wet", "<b>Bath</b>"])
    );
    let id = body["id"].as_str().unwrap().to_owned();
    let old_page = "id=&text=Old&description=&due_offset=&start_offset=";
    let r = send(&router, api(SaveTaskTemplate::PATH, old_page, &token)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert!(r.body.contains("\"subtasks\":[]"), "{}", r.body);
    let before = sub_world(&pool).await;
    let secret = "SECRET<b>";
    let fifty_one = (1..=51)
        .map(|i| format!("{secret}{i}"))
        .collect::<Vec<_>>()
        .join("\n");
    for (subtasks, code) in [
        (fifty_one.as_str(), "template_subtasks"),
        ("SECRET\n\nb", "title_empty"),
        ("SECRET\u{7}", "title_chars"),
        ("SECRET\u{202e}", "title_chars"),
        ("SECRET #a #b #c #d #e #f #g #h #i #j #k", "tag_count"),
    ] {
        for target in ["", id.as_str()] {
            let r = send(
                &router,
                api(
                    SaveTaskTemplate::PATH,
                    tt_body(target, "Clean", subtasks),
                    &token,
                ),
            )
            .await;
            assert_eq!(r.status, StatusCode::BAD_REQUEST, "{code}: {}", r.body);
            assert_eq!(r.body, format!("ServerError|{code}"));
        }
    }
    assert_eq!(sub_world(&pool).await, before);
}

/// TK015: `save_event_template` takes `sub\t\t<text>` lines and returns them with
/// `subtask: true`; a first or a dated subtask line is 400 `template_subtask`, 51
/// lines with subtasks 400 `template_tasks`; nothing is written.
#[sqlx::test]
async fn save_event_template_with_subtask_lines_over_http(pool: PgPool) {
    let token = login(&pool).await;
    let (_, tag) = insert_tag(&pool, "Trip").await;
    let router = super::app(&pool);
    let r = send(
        &router,
        api(
            SaveEventTemplate::PATH,
            et_body("", "Vacation", &tag, "1\tPack\nsub\t\tSocks #bag"),
            &token,
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let body: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(
        body["tasks"],
        serde_json::json!([
            { "text": "Pack", "days_before": 1, "phase": "before", "subtask": false },
            { "text": "Socks #bag", "days_before": null, "phase": "before", "subtask": true }
        ])
    );
    let before = sub_world(&pool).await;
    let fifty_one = format!("1\tA{}", "\nsub\t\ts".repeat(50));
    for (lines, code) in [
        ("sub\t\tSECRET", "template_subtask"),
        ("1\tA\nsub\t3\tSECRET", "template_subtask"),
        ("1\tA\nsub\t0\tSECRET", "template_subtask"),
        (fifty_one.as_str(), "template_tasks"),
        ("1\tA\nsub\t\t", "title_empty"),
        ("1\tA\nsub\t\tSECRET\u{1b}", "title_chars"),
        ("1\tA\nsubtask\t\tSECRET", "event_phase"),
    ] {
        let r = send(
            &router,
            api(
                SaveEventTemplate::PATH,
                et_body("", "New", &tag, lines),
                &token,
            ),
        )
        .await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{code}: {}", r.body);
        assert_eq!(r.body, format!("ServerError|{code}"));
    }
    assert_eq!(sub_world(&pool).await, before);
}

/// One call of every writing function with subtasks in play, as (label, path,
/// body): saving and editing both kinds with subtask lines, "Save as template" of a
/// task and an event with subtasks, and creating an event from a template with
/// subtask lines.
fn writing_calls(
    tpl: &str,
    etpl: &str,
    task: &str,
    tag: &str,
    ev: &str,
) -> Vec<(&'static str, &'static str, String)> {
    vec![
        (
            "new task template",
            SaveTaskTemplate::PATH,
            tt_body("", "csrf", "a\nb"),
        ),
        (
            "edit task template",
            SaveTaskTemplate::PATH,
            tt_body(tpl, "csrf", ""),
        ),
        (
            "new event template",
            SaveEventTemplate::PATH,
            et_body("", "csrf", tag, "1\tA\nsub\t\tb"),
        ),
        (
            "edit event template",
            SaveEventTemplate::PATH,
            et_body(etpl, "csrf", tag, "1\tA"),
        ),
        (
            "save task as template",
            SaveTaskAsTemplate::PATH,
            format!("task={task}"),
        ),
        (
            "save event as template",
            SaveEventAsTemplate::PATH,
            format!("event={ev}"),
        ),
        (
            "create event from template",
            CreateEvent::PATH,
            format!(
                "name=Csrf&start_date=2026-12-20&end_date=2026-12-22&tags={}&pauses=&template={}",
                enc(tag),
                enc(etpl)
            ),
        ),
    ]
}

/// Templates and tasks with subtasks for the guard tests: (task template, event
/// template, parent task, tag, event).
async fn fixtures(pool: &PgPool) -> (String, String, String, String, String) {
    let (tag_id, tag) = insert_tag(pool, "T").await;
    let tpl = task_template(pool, "tpl", "one\ntwo").await;
    let etpl = event_template(pool, "Etpl", &tag, "1\tline\nsub\t\tunder").await;
    let (parent, task) = add(pool, "a task", None, None).await;
    let child: i64 = sqlx::query_scalar(
        "INSERT INTO tasks (title, parent_id) VALUES ('child', $1) RETURNING id",
    )
    .bind(parent)
    .fetch_one(pool)
    .await
    .unwrap();
    link(pool, parent, tag_id).await;
    link(pool, child, tag_id).await;
    let ev = crate::tasks::event_store::create_event(
        pool,
        &crate::tasks::events::EventForm {
            name: "Ev",
            start: "2026-12-01",
            end: "2026-12-05",
            tags: &tag,
            pauses: "",
        },
        Some(NOW),
    )
    .await
    .unwrap()
    .id;
    (tpl, etpl, task, tag, ev)
}

/// TK015-A4 "CSRF": with subtasks in every payload, a foreign, `null` or missing
/// `Origin` writes nothing: 403 `origin`, the form action a redirect.
#[sqlx::test]
async fn subtask_payloads_refuse_foreign_origins(pool: PgPool) {
    let token = login(&pool).await;
    let (tpl, etpl, task, tag, ev) = fixtures(&pool).await;
    let before = sub_world(&pool).await;
    let router = super::app(&pool);
    for origin in BAD_ORIGINS {
        for (label, path, body) in writing_calls(&tpl, &etpl, &task, &tag, &ev) {
            let r = send(&router, api(path, body, &token).origin(origin)).await;
            assert_eq!(r.status, StatusCode::FORBIDDEN, "{label} {origin:?}");
            assert_eq!(r.body, "ServerError|origin", "{label} {origin:?}");
        }
        let r = send(
            &router,
            Call::post(
                CreateTaskFromTemplate::PATH,
                format!("template={tpl}&view=all"),
            )
            .session(&token)
            .origin(origin),
        )
        .await;
        assert!(redirects_to(&r, "/?view=all&error=origin"), "{origin:?}");
    }
    assert_eq!(sub_world(&pool).await, before);
}

/// TK015-A4 "Session": with subtasks in every payload, no valid session writes
/// nothing: 401, the form action a redirect to `/login`.
#[sqlx::test]
async fn subtask_payloads_without_a_session_write_nothing(pool: PgPool) {
    let (tpl, etpl, task, tag, ev) = fixtures(&pool).await;
    let cookies = invalid_cookies(&pool).await;
    let before = sub_world(&pool).await;
    let router = super::app(&pool);
    for cookie in cookies {
        for (label, path, body) in writing_calls(&tpl, &etpl, &task, &tag, &ev) {
            let mut call = Call::post(path, body).json();
            if let Some(c) = &cookie {
                call = call.cookie(c.clone());
            }
            let r = send(&router, call).await;
            assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{label} {cookie:?}");
        }
        let mut call = Call::post(
            CreateTaskFromTemplate::PATH,
            format!("template={tpl}&view=all"),
        );
        if let Some(c) = &cookie {
            call = call.cookie(c.clone());
        }
        let r = send(&router, call).await;
        assert!(redirects_to(&r, "/login"), "{cookie:?}: {}", r.location());
    }
    assert_eq!(sub_world(&pool).await, before);
}

/// TK015 "Use" over HTTP: the form action creates the task with its subtasks; a
/// limit reached at a subtask redirects with its code and writes nothing.
#[sqlx::test]
async fn create_task_from_template_with_subtasks_over_http(pool: PgPool) {
    let token = login(&pool).await;
    let tpl = task_template(&pool, "Clean", "Kitchen\nBath").await;
    let router = super::app(&pool);
    let r = send(
        &router,
        Call::post(
            CreateTaskFromTemplate::PATH,
            format!("template={tpl}&view=all"),
        )
        .session(&token),
    )
    .await;
    assert!(
        redirects_to(&r, "/?view=all&notice=from_template"),
        "{} {}",
        r.status,
        r.location()
    );
    let rows: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT t.title, p.title FROM tasks t LEFT JOIN tasks p ON p.id = t.parent_id ORDER BY t.id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        rows,
        [
            ("Clean".to_owned(), None),
            ("Kitchen".to_owned(), Some("Clean".to_owned())),
            ("Bath".to_owned(), Some("Clean".to_owned())),
        ]
    );
    // 497 active: the second subtask would be the 501st.
    sqlx::query(
        "INSERT INTO tasks (title, created_at)
         SELECT 's' || g, '2020-01-01' FROM generate_series(1, 495) g",
    )
    .execute(&pool)
    .await
    .unwrap();
    let before = sub_world(&pool).await;
    let r = send(
        &router,
        Call::post(
            CreateTaskFromTemplate::PATH,
            format!("template={tpl}&view=all"),
        )
        .session(&token),
    )
    .await;
    assert!(
        redirects_to(&r, "/?view=all&error=task_limit"),
        "{} {}",
        r.status,
        r.location()
    );
    assert_eq!(sub_world(&pool).await, before);
}

/// TK015 "Rendering": the Templates page shows the number of subtasks of a task
/// template and counts only the task lines of an event template; subtask texts
/// never appear as markup.
#[sqlx::test]
async fn templates_page_counts_subtasks(pool: PgPool) {
    let token = login(&pool).await;
    let (_, tag) = insert_tag(&pool, "T").await;
    task_template(&pool, "One", "<img src=x onerror=alert(1)>").await;
    ts::save_task_template(
        &pool,
        "",
        &TaskTemplateForm {
            text: "Two",
            due_offset: "3",
            subtasks: "a\nb",
            ..Default::default()
        },
        Some(NOW - 50_000),
    )
    .await
    .unwrap();
    event_template(
        &pool,
        "Ev",
        &tag,
        "1\tA\nsub\t\t<script>x</script>\nsub\t\tc\n\tB",
    )
    .await;
    let r = send(&super::app(&pool), Call::get("/templates").session(&token)).await;
    assert_eq!(r.status, StatusCode::OK);
    let html = markup(&r.body);
    for needle in [
        "1 subtask<",
        "due in 3 days · 2 subtasks",
        "3 days · 2 tasks<",
    ] {
        assert!(html.contains(needle), "{needle}: {html}");
    }
    assert!(!r.body.contains("<img src=x"), "raw subtask markup");
    assert!(!r.body.contains("<script>x"), "raw subtask markup");
}
