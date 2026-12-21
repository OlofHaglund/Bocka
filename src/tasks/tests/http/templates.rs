//! HTTP tests for task templates (TK008) and event templates (EV002): every
//! server function through the real router (session, Origin, status codes and
//! error codes, redirects of the form action, the `tz` cookie), and the
//! server-rendered markup (the Templates page, the pane link, the create form's
//! templates button, the event header's "Save as template", the create-event
//! dialog's Template select, escaping). Database rules are in `../templates.rs`.

use axum::http::{StatusCode, header};
use leptos::server_fn::ServerFn;
use sqlx::PgPool;

use super::{
    BAD_ORIGINS, BODY_LIMIT, Call, api, db_date, enc, invalid_cookies, login,
    pages::{attr, markup, tag_with, tags},
    redirects_to, send, world,
};
use crate::tasks::{
    event_api::CreateEvent,
    template_api::{
        CreateTaskFromTemplate, DeleteTemplate, ListTaskChoices, ListTemplates,
        SaveEventAsTemplate, SaveEventTemplate, SaveTaskAsTemplate, SaveTaskTemplate,
    },
    template_store as ts,
    templates::{EventTemplateForm, TaskTemplateForm},
    tests::{NOW, UNKNOWN, add, insert_tag, link},
};

/// [`world`] plus every template table and the events.
async fn tpl_world(pool: &PgPool) -> String {
    let rows: Vec<(String, Option<i32>, f64)> = sqlx::query_as(
        "SELECT text, due_offset, extract(epoch FROM updated_at)::float8
           FROM task_templates ORDER BY id",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    let events: Vec<(String, Option<i32>, f64)> = sqlx::query_as(
        "SELECT name, length_days, extract(epoch FROM updated_at)::float8
           FROM event_templates ORDER BY id",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    let c: (i64, i64, i64, i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM task_template_recurrence),
                (SELECT count(*) FROM event_template_tags),
                (SELECT count(*) FROM event_template_pauses),
                (SELECT count(*) FROM event_template_tasks),
                (SELECT count(*) FROM events), (SELECT count(*) FROM event_pauses)",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    format!("{} {rows:?} {events:?} {c:?}", world(pool).await)
}

/// A task template saved directly (one minute apart, outside the rate).
async fn task_template(pool: &PgPool, text: &str, due: &str) -> String {
    let n: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM task_templates) + (SELECT count(*) FROM event_templates)",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    ts::save_task_template(
        pool,
        "",
        &TaskTemplateForm {
            text,
            due_offset: due,
            ..Default::default()
        },
        Some(NOW - 100_000 + 61 * n),
    )
    .await
    .unwrap()
    .id
}

/// An event template saved directly.
async fn event_template(pool: &PgPool, name: &str, tags: &str, lines: &str) -> String {
    let n: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM task_templates) + (SELECT count(*) FROM event_templates)",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    ts::save_event_template(
        pool,
        "",
        &EventTemplateForm {
            name,
            length: "3",
            tags,
            pauses: "",
            tasks: lines,
        },
        Some(NOW - 100_000 + 61 * n),
    )
    .await
    .unwrap()
    .id
}

/// An event created directly; returns its handle.
async fn event(pool: &PgPool, name: &str, tag: &str) -> String {
    let form = crate::tasks::events::EventForm {
        name,
        start: "2026-12-01",
        end: "2026-12-05",
        tags: tag,
        pauses: "",
    };
    crate::tasks::event_store::create_event(pool, &form, Some(NOW))
        .await
        .unwrap()
        .id
}

/// The body of `save_task_template`.
fn tt_body(id: &str, text: &str, due: &str, start: &str) -> String {
    format!(
        "id={}&text={}&description=&due_offset={}&start_offset={}",
        enc(id),
        enc(text),
        enc(due),
        enc(start)
    )
}

/// The body of `save_event_template`.
fn et_body(id: &str, name: &str, length: &str, tags: &str, lines: &str) -> String {
    format!(
        "id={}&name={}&length_days={}&tags={}&pauses=&tasks={}",
        enc(id),
        enc(name),
        enc(length),
        enc(tags),
        enc(lines)
    )
}

/// The body of `create_event` with a template.
fn ev_body(name: &str, tag: &str, template: &str) -> String {
    format!(
        "name={}&start_date=2026-12-20&end_date=2026-12-22&tags={}&pauses=&template={}",
        enc(name),
        enc(tag),
        enc(template)
    )
}

/// The body of the form action.
fn use_body(template: &str, view: &str) -> String {
    format!("template={}&view={}", enc(template), enc(view))
}

/// A read-only JSON call without `Origin`.
fn read(path: &str, token: &str) -> Call<'static> {
    let mut call = Call::post(path, "").json().session(token);
    call.origin = None;
    call
}

/// One call of every writing function, as (label, path, body).
fn writing_calls(
    tpl: &str,
    etpl: &str,
    task: &str,
    tag: &str,
    ev: &str,
) -> Vec<(&'static str, &'static str, String)> {
    vec![
        (
            "save_task_template",
            SaveTaskTemplate::PATH,
            tt_body("", "csrf", "1", ""),
        ),
        (
            "save_task_template edit",
            SaveTaskTemplate::PATH,
            tt_body(tpl, "changed", "", ""),
        ),
        (
            "save_event_template",
            SaveEventTemplate::PATH,
            et_body("", "csrf", "2", tag, "1\tline"),
        ),
        (
            "save_event_template edit",
            SaveEventTemplate::PATH,
            et_body(etpl, "changed", "2", tag, ""),
        ),
        (
            "save_task_as_template",
            SaveTaskAsTemplate::PATH,
            format!("task={task}"),
        ),
        (
            "save_event_as_template",
            SaveEventAsTemplate::PATH,
            format!("event={ev}"),
        ),
        ("delete_template", DeleteTemplate::PATH, format!("id={tpl}")),
        (
            "delete_template event",
            DeleteTemplate::PATH,
            format!("id={etpl}"),
        ),
        (
            "create_event with template",
            CreateEvent::PATH,
            ev_body("Csrf event", tag, etpl),
        ),
    ]
}

// ---------------------------------------------------------------------------
// Server functions
// ---------------------------------------------------------------------------

/// TK008, EV002: `list_templates` returns both kinds as JSON, private, without
/// internal ids; without a valid session it is 401 and reads nothing.
#[sqlx::test]
async fn list_templates_needs_a_session(pool: PgPool) {
    let (_, tag) = insert_tag(&pool, "T").await;
    let t = task_template(&pool, "TOPSECRET-TASK #home", "2").await;
    let e = event_template(&pool, "TOPSECRET-EVENT", &tag, "1\tTOPSECRET-LINE").await;
    let cookies = invalid_cookies(&pool).await;
    let router = super::app(&pool);
    for cookie in cookies {
        let mut call = Call::post(ListTemplates::PATH, "").json();
        call.origin = None;
        if let Some(c) = &cookie {
            call = call.cookie(c.clone());
        }
        let r = send(&router, call).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{cookie:?}");
        assert_eq!(r.body, "ServerError|unauthenticated");
    }
    let token = login(&pool).await;
    let r = send(&router, read(ListTemplates::PATH, &token)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.headers[header::CACHE_CONTROL], "private, no-store");
    for needle in [
        &t,
        &e,
        "TOPSECRET-TASK #home",
        "TOPSECRET-EVENT",
        "TOPSECRET-LINE",
    ] {
        assert!(r.body.contains(needle), "{needle}: {}", r.body);
    }
    for leak in [
        "\"id\":1,",
        "\"id\":1}",
        "template_id",
        "position",
        "name_key",
    ] {
        assert!(!r.body.contains(leak), "{leak}: {}", r.body);
    }
}

/// EV002-A6: `list_task_choices` is 401 without a valid session, with no task
/// text in the answer. With one it returns only `id` and `text` per task, a
/// hostile title as plain JSON data. Nothing is written.
#[sqlx::test]
async fn list_task_choices_needs_a_session_and_only_reads(pool: PgPool) {
    let hostile = "TOPSECRET <img src=x onerror=alert(1)></script>";
    let (id, task) = add(&pool, hostile, Some("2026-12-01"), None).await;
    let (tag, _) = insert_tag(&pool, "HIDDENTAG").await;
    link(&pool, id, tag).await;
    let cookies = invalid_cookies(&pool).await;
    let token = login(&pool).await;
    let before = tpl_world(&pool).await;
    let router = super::app(&pool);
    for cookie in cookies {
        let mut call = Call::post(ListTaskChoices::PATH, "").json();
        call.origin = None;
        if let Some(c) = &cookie {
            call = call.cookie(c.clone());
        }
        let r = send(&router, call).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{cookie:?}");
        assert_eq!(r.body, "ServerError|unauthenticated");
    }
    let r = send(&router, read(ListTaskChoices::PATH, &token)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.headers[header::CONTENT_TYPE], "application/json");
    assert_eq!(r.headers[header::CACHE_CONTROL], "private, no-store");
    let body: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    // Equality also rules out any further key.
    assert_eq!(
        body,
        serde_json::json!([{ "id": task, "text": format!("{hostile} #HIDDENTAG"), "subtasks": [] }])
    );
    assert_eq!(tpl_world(&pool).await, before);
}

/// TK008 "Using a task template": the form action creates the task and redirects
/// to the view with `notice=from_template`; a hostile view falls back to today.
#[sqlx::test]
async fn create_task_from_template_redirects_with_the_notice(pool: PgPool) {
    let token = login(&pool).await;
    let t = task_template(&pool, "From template #tpl", "").await;
    let router = super::app(&pool);
    for (view, want) in [
        ("all", "/?view=all&notice=from_template"),
        ("tomorrow", "/?view=tomorrow&notice=from_template"),
        ("<script>", "/?view=today&notice=from_template"),
    ] {
        let r = send(
            &router,
            Call::post(CreateTaskFromTemplate::PATH, use_body(&t, view)).session(&token),
        )
        .await;
        assert!(
            redirects_to(&r, want),
            "{view}: {} {}",
            r.status,
            r.location()
        );
    }
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM tasks WHERE title = 'From template'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 3);
}

/// TK008-A4: unknown, malformed and cross-type handles redirect with
/// `error=template_gone` and write nothing; the handle is not echoed.
#[sqlx::test]
async fn create_task_from_template_with_bad_handles(pool: PgPool) {
    let token = login(&pool).await;
    let (_, tag) = insert_tag(&pool, "T").await;
    let (_, task) = add(&pool, "a task", None, None).await;
    let e = event_template(&pool, "Ev", &tag, "").await;
    let before = tpl_world(&pool).await;
    let router = super::app(&pool);
    for h in [
        "",
        "1",
        "zzz'--",
        UNKNOWN,
        task.as_str(),
        tag.as_str(),
        e.as_str(),
    ] {
        let r = send(
            &router,
            Call::post(CreateTaskFromTemplate::PATH, use_body(h, "all")).session(&token),
        )
        .await;
        assert!(
            redirects_to(&r, "/?view=all&error=template_gone"),
            "{h:?}: {} {}",
            r.status,
            r.location()
        );
    }
    assert_eq!(tpl_world(&pool).await, before);
}

/// TK008 "Use": the dates come from today in the zone of the `tz` cookie.
#[sqlx::test]
async fn create_task_from_template_uses_the_tz_cookie(pool: PgPool) {
    let token = login(&pool).await;
    let t = task_template(&pool, "Zoned", "2").await;
    let router = super::app(&pool);
    for zone in ["Pacific/Kiritimati", "Pacific/Pago_Pago", "UTC"] {
        let want = db_date(&pool, zone, 2).await;
        let r = send(
            &router,
            Call::post(CreateTaskFromTemplate::PATH, use_body(&t, "all"))
                .session(&token)
                .tz(zone),
        )
        .await;
        assert!(
            redirects_to(&r, "/?view=all&notice=from_template"),
            "{zone}"
        );
        let due: String =
            sqlx::query_scalar("SELECT due_date::text FROM tasks ORDER BY id DESC LIMIT 1")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(due, want, "{zone}");
    }
}

/// TK008-A1, EV002-A2 "CSRF": every writing function with a foreign, `null` or
/// missing `Origin` writes nothing: 403 `origin` for dialog functions, a redirect
/// with `error=origin` for the form action.
#[sqlx::test]
async fn writing_functions_refuse_foreign_origins(pool: PgPool) {
    let token = login(&pool).await;
    let (_, tag) = insert_tag(&pool, "T").await;
    let (_, task) = add(&pool, "a task", None, None).await;
    let tpl = task_template(&pool, "tpl", "1").await;
    let etpl = event_template(&pool, "Etpl", &tag, "1\tline").await;
    let ev = event(&pool, "Ev", &tag).await;
    let before = tpl_world(&pool).await;
    let router = super::app(&pool);
    for origin in BAD_ORIGINS {
        for (label, path, body) in writing_calls(&tpl, &etpl, &task, &tag, &ev) {
            let r = send(&router, api(path, body, &token).origin(origin)).await;
            assert_eq!(r.status, StatusCode::FORBIDDEN, "{label} {origin:?}");
            assert_eq!(r.body, "ServerError|origin", "{label} {origin:?}");
        }
        let r = send(
            &router,
            Call::post(CreateTaskFromTemplate::PATH, use_body(&tpl, "all"))
                .session(&token)
                .origin(origin),
        )
        .await;
        assert!(
            redirects_to(&r, "/?view=all&error=origin"),
            "{origin:?}: {} {}",
            r.status,
            r.location()
        );
    }
    assert_eq!(tpl_world(&pool).await, before);
}

/// TK008-A1, EV002-A2 "Session": every writing function without a valid session
/// writes nothing: 401 for dialog functions, a redirect to `/login` for the form
/// action.
#[sqlx::test]
async fn writing_functions_without_a_session_write_nothing(pool: PgPool) {
    let (_, tag) = insert_tag(&pool, "T").await;
    let (_, task) = add(&pool, "a task", None, None).await;
    let tpl = task_template(&pool, "tpl", "1").await;
    let etpl = event_template(&pool, "Etpl", &tag, "1\tline").await;
    let ev = event(&pool, "Ev", &tag).await;
    let cookies = invalid_cookies(&pool).await;
    let before = tpl_world(&pool).await;
    let router = super::app(&pool);
    for cookie in cookies {
        for (label, path, body) in writing_calls(&tpl, &etpl, &task, &tag, &ev) {
            let mut call = Call::post(path, body).json();
            if let Some(c) = &cookie {
                call = call.cookie(c.clone());
            }
            let r = send(&router, call).await;
            assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{label} {cookie:?}");
            assert_eq!(r.body, "ServerError|unauthenticated", "{label}");
        }
        let mut call = Call::post(CreateTaskFromTemplate::PATH, use_body(&tpl, "all"));
        if let Some(c) = &cookie {
            call = call.cookie(c.clone());
        }
        let r = send(&router, call).await;
        assert!(redirects_to(&r, "/login"), "{cookie:?}: {}", r.location());
    }
    assert_eq!(tpl_world(&pool).await, before);
}

/// TK008: `save_task_template` creates (empty id) and edits (with id), returns
/// the template as JSON; rule errors are 400 with their code only, an unknown or
/// malformed id is 404 `template_gone`; nothing is written on failure.
#[sqlx::test]
async fn save_task_template_over_http(pool: PgPool) {
    let token = login(&pool).await;
    let router = super::app(&pool);
    let body = format!(
        "{}&recur=weekly&recur_weekday=15&remind_at=07%3A00",
        tt_body("", "Water #plants", "3", "1")
    );
    let r = send(&router, api(SaveTaskTemplate::PATH, body, &token)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.headers[header::CONTENT_TYPE], "application/json");
    assert!(r.body.contains("\"text\":\"Water #plants\""), "{}", r.body);
    assert!(r.body.contains("\"remind_at\":\"07:00\""), "{}", r.body);
    let id: String = sqlx::query_scalar("SELECT public_id::text FROM task_templates")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(r.body.contains(&id));
    let r = send(
        &router,
        api(
            SaveTaskTemplate::PATH,
            tt_body(&id, "Renamed", "", ""),
            &token,
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert!(r.body.contains("\"text\":\"Renamed\""));
    let before = tpl_world(&pool).await;
    let secret = "SECRET<b>";
    let cases: Vec<(String, StatusCode, &str)> = vec![
        (
            tt_body("", "", "", ""),
            StatusCode::BAD_REQUEST,
            "title_empty",
        ),
        (
            tt_body("", &format!("{secret}{}", "x".repeat(300)), "", ""),
            StatusCode::BAD_REQUEST,
            "title_long",
        ),
        (
            tt_body("", secret, "366", ""),
            StatusCode::BAD_REQUEST,
            "template_offset",
        ),
        (
            tt_body("", secret, "-1", ""),
            StatusCode::BAD_REQUEST,
            "template_offset",
        ),
        (
            tt_body("", secret, "1", "2"),
            StatusCode::BAD_REQUEST,
            "date_order",
        ),
        (
            format!(
                "{}&recur=weekly&recur_weekday=1",
                tt_body("", secret, "", "")
            ),
            StatusCode::BAD_REQUEST,
            "recur_needs_due",
        ),
        (
            format!("{}&remind_at=07%3A03", tt_body("", secret, "1", "")),
            StatusCode::BAD_REQUEST,
            "remind_invalid",
        ),
        (
            tt_body(UNKNOWN, secret, "", ""),
            StatusCode::NOT_FOUND,
            "template_gone",
        ),
        (
            tt_body("1", secret, "", ""),
            StatusCode::NOT_FOUND,
            "template_gone",
        ),
        (
            tt_body("zzz", secret, "", ""),
            StatusCode::NOT_FOUND,
            "template_gone",
        ),
    ];
    for (body, status, code) in cases {
        let r = send(&router, api(SaveTaskTemplate::PATH, body, &token)).await;
        assert_eq!(r.status, status, "{code}: {}", r.body);
        assert_eq!(r.body, format!("ServerError|{code}"));
    }
    assert_eq!(tpl_world(&pool).await, before);
}

/// EV002: `save_event_template` with the documented `tasks` field (lines split by
/// `\n`, `<days>\t<text>`); errors are 400 or 404 with their code.
#[sqlx::test]
async fn save_event_template_over_http(pool: PgPool) {
    let token = login(&pool).await;
    let (_, tag) = insert_tag(&pool, "Trip").await;
    let router = super::app(&pool);
    let r = send(
        &router,
        api(
            SaveEventTemplate::PATH,
            et_body("", "Vacation", "14", &tag, "1\tPack #travel\n\tBuy tickets"),
            &token,
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert!(r.body.contains("\"length_days\":14"), "{}", r.body);
    assert!(r.body.contains("\"days_before\":1"), "{}", r.body);
    assert!(r.body.contains("\"days_before\":null"), "{}", r.body);
    assert!(r.body.contains(&tag));
    let before = tpl_world(&pool).await;
    let lines51 = vec!["x"; 51].join("\n");
    let cases: Vec<(String, StatusCode, &str)> = vec![
        (
            et_body("", "vacation", "3", &tag, ""),
            StatusCode::BAD_REQUEST,
            "template_name_taken",
        ),
        (
            et_body("", "V", "0", &tag, ""),
            StatusCode::BAD_REQUEST,
            "template_length",
        ),
        (
            et_body("", "V", "367", &tag, ""),
            StatusCode::BAD_REQUEST,
            "template_length",
        ),
        (
            et_body("", "V", "3", "", ""),
            StatusCode::BAD_REQUEST,
            "event_tags",
        ),
        (
            et_body("", "V", "3", UNKNOWN, ""),
            StatusCode::NOT_FOUND,
            "tag_gone",
        ),
        (
            et_body("", "V", "3", &tag, &lines51),
            StatusCode::BAD_REQUEST,
            "template_tasks",
        ),
        (
            et_body("", "V", "3", &tag, "a\n\nb"),
            StatusCode::BAD_REQUEST,
            "title_empty",
        ),
        (
            et_body("", "V", "3", &tag, "366\tx"),
            StatusCode::BAD_REQUEST,
            "template_offset",
        ),
        (
            et_body(UNKNOWN, "V", "3", &tag, ""),
            StatusCode::NOT_FOUND,
            "template_gone",
        ),
    ];
    for (body, status, code) in cases {
        let r = send(&router, api(SaveEventTemplate::PATH, body, &token)).await;
        assert_eq!(r.status, status, "{code}: {}", r.body);
        assert_eq!(r.body, format!("ServerError|{code}"));
    }
    assert_eq!(tpl_world(&pool).await, before);
}

/// EV002 "Unknown length": the dialog's empty field is saved as no length, and the
/// Templates page shows "Any length" for it and the days for the others.
#[sqlx::test]
async fn an_empty_length_is_saved_and_shown_as_any_length(pool: PgPool) {
    let token = login(&pool).await;
    let (_, tag) = insert_tag(&pool, "Trip").await;
    event_template(&pool, "Vacation", &tag, "").await;
    let router = super::app(&pool);
    let get = async || {
        let r = send(&router, Call::get("/templates").session(&token)).await;
        markup(&r.body)
    };
    let html = get().await;
    assert!(html.contains("3 days") && !html.contains("Any length"));
    let body = et_body("", "Work trip", "", &tag, "during\t200\tReport");
    let r = send(&router, api(SaveEventTemplate::PATH, body, &token)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert!(r.body.contains("\"length_days\":null"), "{}", r.body);
    let html = get().await;
    assert!(html.contains("3 days"), "{html}");
    assert_eq!(html.matches("Any length").count(), 1, "{html}");
}

/// EV002: an event template with every text at its maximum, in the characters that take
/// most room (12 bytes each when percent-encoded), fits in one request together with
/// 50 paused tasks: an emoji name, 10 tags and 50 task lines of 200 emoji with the
/// longest phase and offset. All of it is stored. (500 paused tasks with ordinary
/// text: `many_pauses.rs`.)
#[sqlx::test]
async fn the_longest_texts_of_an_event_template_fit_in_one_request(pool: PgPool) {
    let token = login(&pool).await;
    let mut tag_handles = Vec::new();
    for i in 0..10 {
        tag_handles.push(insert_tag(&pool, &format!("tag{i}")).await.1);
    }
    let mut pauses = Vec::new();
    for i in 0..50 {
        let (id, handle) = add(&pool, &format!("r{i}"), Some("2026-12-01"), None).await;
        sqlx::query(
            "INSERT INTO task_recurrence (task_id, kind, weekday, anchor)
             VALUES ($1, 'weekly', 2, '2026-12-01')",
        )
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
        pauses.push(handle);
    }
    let text = "\u{1F600}".repeat(200);
    let line = format!("start_day\t000\t{text}");
    let body = format!(
        "id=&name={}&length_days=366&tags={}&pauses={}&tasks={}",
        enc(&"\u{1F3D6}".repeat(50)),
        enc(&tag_handles.join(" ")),
        enc(&pauses.join(" ")),
        enc(&vec![line; 50].join("\n"))
    );
    println!(
        "largest event template: {} of {BODY_LIMIT} bytes",
        body.len()
    );
    assert!(body.len() > 120_000, "{}", body.len());
    let r = send(
        &super::app(&pool),
        api(SaveEventTemplate::PATH, body, &token),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{:.200}", r.body);
    let stored: (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM event_template_tasks WHERE text = $1),
                (SELECT count(*) FROM event_template_pauses),
                (SELECT count(*) FROM event_template_tags)",
    )
    .bind(&text)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(stored, (50, 50, 10));
}

/// TK008, EV002: "Save as template" over HTTP returns the new template;
/// unknown handles are 404 `task_gone` / `view_gone`; a taken event template name
/// is 400 `template_name_taken`.
#[sqlx::test]
async fn save_as_template_over_http(pool: PgPool) {
    let token = login(&pool).await;
    let (_, tag) = insert_tag(&pool, "Trip").await;
    let (_, task) = add(&pool, "Copy me", None, None).await;
    let ev = event(&pool, "Holiday", &tag).await;
    let router = super::app(&pool);
    let r = send(
        &router,
        api(SaveTaskAsTemplate::PATH, format!("task={task}"), &token),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert!(r.body.contains("\"text\":\"Copy me\""), "{}", r.body);
    let r = send(
        &router,
        api(SaveEventAsTemplate::PATH, format!("event={ev}"), &token),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert!(r.body.contains("\"name\":\"Holiday\""), "{}", r.body);
    let before = tpl_world(&pool).await;
    for h in [UNKNOWN, "1", ev.as_str()] {
        let r = send(
            &router,
            api(SaveTaskAsTemplate::PATH, format!("task={h}"), &token),
        )
        .await;
        assert_eq!(
            (r.status, r.body.as_str()),
            (StatusCode::NOT_FOUND, "ServerError|task_gone")
        );
    }
    for h in [UNKNOWN, "1", task.as_str()] {
        let r = send(
            &router,
            api(SaveEventAsTemplate::PATH, format!("event={h}"), &token),
        )
        .await;
        assert_eq!(
            (r.status, r.body.as_str()),
            (StatusCode::NOT_FOUND, "ServerError|view_gone")
        );
    }
    let r = send(
        &router,
        api(SaveEventAsTemplate::PATH, format!("event={ev}"), &token),
    )
    .await;
    assert_eq!(
        (r.status, r.body.as_str()),
        (StatusCode::BAD_REQUEST, "ServerError|template_name_taken")
    );
    assert_eq!(tpl_world(&pool).await, before);
}

/// TK008: `delete_template` deletes either kind; again (or unknown) is 404
/// `template_gone`.
#[sqlx::test]
async fn delete_template_over_http(pool: PgPool) {
    let token = login(&pool).await;
    let (_, tag) = insert_tag(&pool, "T").await;
    let t = task_template(&pool, "tpl", "").await;
    let e = event_template(&pool, "Ev", &tag, "").await;
    let router = super::app(&pool);
    for h in [&t, &e] {
        let r = send(
            &router,
            api(DeleteTemplate::PATH, format!("id={h}"), &token),
        )
        .await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        let r = send(
            &router,
            api(DeleteTemplate::PATH, format!("id={h}"), &token),
        )
        .await;
        assert_eq!(
            (r.status, r.body.as_str()),
            (StatusCode::NOT_FOUND, "ServerError|template_gone")
        );
    }
    let n: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM task_templates) + (SELECT count(*) FROM event_templates)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(n, 0);
}

/// EV002 "Use": `create_event` with a template creates the event and its tasks;
/// an unknown template is 404 `template_gone` and writes nothing; without the
/// field it is a plain event.
#[sqlx::test]
async fn create_event_with_a_template_over_http(pool: PgPool) {
    let token = login(&pool).await;
    let (_, tag) = insert_tag(&pool, "Trip").await;
    let e = event_template(&pool, "Vacation", &tag, "2\tPack\n\tTickets").await;
    let router = super::app(&pool);
    let before = tpl_world(&pool).await;
    for h in [UNKNOWN, "1", "zzz"] {
        let r = send(
            &router,
            api(CreateEvent::PATH, ev_body("Vacation", &tag, h), &token),
        )
        .await;
        assert_eq!(
            (r.status, r.body.as_str()),
            (StatusCode::NOT_FOUND, "ServerError|template_gone"),
            "{h}"
        );
    }
    assert_eq!(tpl_world(&pool).await, before);
    let r = send(
        &router,
        api(CreateEvent::PATH, ev_body("Vacation", &tag, &e), &token),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let tasks: Vec<(String, Option<String>)> =
        sqlx::query_as("SELECT title, due_date::text FROM tasks ORDER BY title")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        tasks,
        [
            ("Pack".to_owned(), Some("2026-12-18".to_owned())),
            ("Tickets".to_owned(), None)
        ]
    );
    let body =
        "name=Plain&start_date=2026-12-24&end_date=2026-12-25&tags=".to_owned() + &tag + "&pauses=";
    let r = send(&router, api(CreateEvent::PATH, body, &token)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM tasks")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 2);
}

/// TK008-A5: the 11th new template within a minute is 400 `template_rate` over
/// HTTP (database clock), shared by both kinds.
#[sqlx::test]
async fn template_rate_over_http(pool: PgPool) {
    let token = login(&pool).await;
    let (_, tag) = insert_tag(&pool, "T").await;
    let router = super::app(&pool);
    for i in 0..10 {
        let (path, body) = if i % 2 == 0 {
            (
                SaveTaskTemplate::PATH,
                tt_body("", &format!("t{i}"), "", ""),
            )
        } else {
            (
                SaveEventTemplate::PATH,
                et_body("", &format!("e{i}"), "1", &tag, ""),
            )
        };
        let r = send(&router, api(path, body, &token)).await;
        assert_eq!(r.status, StatusCode::OK, "{i}: {}", r.body);
    }
    let before = tpl_world(&pool).await;
    let r = send(
        &router,
        api(SaveTaskTemplate::PATH, tt_body("", "t10", "", ""), &token),
    )
    .await;
    assert_eq!(
        (r.status, r.body.as_str()),
        (StatusCode::BAD_REQUEST, "ServerError|template_rate")
    );
    let r = send(
        &router,
        api(
            SaveEventTemplate::PATH,
            et_body("", "e10", "1", &tag, ""),
            &token,
        ),
    )
    .await;
    assert_eq!(
        (r.status, r.body.as_str()),
        (StatusCode::BAD_REQUEST, "ServerError|template_rate")
    );
    assert_eq!(tpl_world(&pool).await, before);
}

// ---------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------

/// TK008 "Rendering": `/templates` needs a session (redirect to `/login`), is
/// `private, no-store`, and shows the heading, both sections with their New
/// buttons and the empty texts.
#[sqlx::test]
async fn templates_page_needs_a_session_and_lists_both_sections(pool: PgPool) {
    let router = super::app(&pool);
    sqlx::query("UPDATE instance SET password_hash = 'not-a-real-hash' WHERE id = 1")
        .execute(&pool)
        .await
        .unwrap();
    let r = send(&router, Call::get("/templates")).await;
    assert!(redirects_to(&r, "/login"), "{} {}", r.status, r.location());
    let token = login(&pool).await;
    let r = send(&router, Call::get("/templates").session(&token)).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.headers[header::CACHE_CONTROL], "private, no-store");
    let html = markup(&r.body);
    for needle in [
        "class=\"task-page settings-page templates-page\"",
        "class=\"pane-bar\"",
        ">Templates</h1>",
        "<h2 id=\"task-templates-heading\">Task templates</h2>",
        "<h2 id=\"event-templates-heading\">Event templates</h2>",
        "New task template",
        "New event template",
        "No task templates yet.",
        "No event templates yet.",
    ] {
        assert!(html.contains(needle), "{needle}: {html}");
    }
    assert!(
        html.find("task-templates-heading").unwrap()
            < html.find("event-templates-heading").unwrap()
    );
}

/// TK008-A2, EV002-A3 "Rendering": hostile template texts and names are escaped
/// text nodes, in no attribute; every entry has its ids, summary and buttons
/// named through `aria-labelledby`.
#[sqlx::test]
async fn templates_page_escapes_hostile_text(pool: PgPool) {
    let token = login(&pool).await;
    let (_, tag) = insert_tag(&pool, "T").await;
    let t = task_template(&pool, "<script>alert(1)</script> \"q\" #x", "3").await;
    let e = event_template(&pool, "<img src=x onerror=1>", &tag, "1\t<b>line</b>").await;
    let r = send(&super::app(&pool), Call::get("/templates").session(&token)).await;
    assert_eq!(r.status, StatusCode::OK);
    let html = markup(&r.body);
    assert!(!r.body.contains("<script>alert(1)"), "raw script in body");
    assert!(!html.contains("<img src=x"));
    assert!(
        html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"),
        "{html}"
    );
    assert!(html.contains("&lt;img src=x onerror=1&gt;"), "{html}");
    for t in tags(&html) {
        assert!(!t.contains("onerror"), "{t}");
        assert!(!t.contains("alert("), "{t}");
    }
    let span = tag_with(&html, &format!("id=\"tt-{t}\"")).expect("task template text");
    assert_eq!(attr(span, "class"), Some("template-text"));
    let span = tag_with(&html, &format!("id=\"et-{e}\"")).expect("event template name");
    assert_eq!(attr(span, "class"), Some("template-text"));
    for (action, owner) in [
        ("tt-edit", "tt"),
        ("tt-delete", "tt"),
        ("tt-create", "tt"),
        ("et-edit", "et"),
        ("et-delete", "et"),
        ("et-use", "et"),
    ] {
        let id = if owner == "tt" { &t } else { &e };
        let button = tag_with(&html, &format!("id=\"{action}-{id}\"")).expect(action);
        assert!(button.starts_with("button"), "{button}");
        assert_eq!(
            attr(button, "aria-labelledby"),
            Some(format!("{action}-{id} {owner}-{id}").as_str())
        );
    }
    assert!(html.contains("due in 3 days"), "{html}");
    assert!(html.contains("3 days · 1 task"), "{html}");
    for label in [">Edit<", ">Delete<", ">Create task<", ">Use<"] {
        assert!(html.contains(label), "{label}");
    }
}

/// `design/tags.md` "Showing tags": the Templates page shows a task template as its
/// title followed by its tags without `#`, each with the outline of a tag; a `#` that
/// makes no tag stays, and a text that breaks the title rules is shown as it is. The
/// stored text and the answer of `list_templates` keep the text as typed. TK008-A2:
/// hostile texts are still escaped.
#[sqlx::test]
async fn templates_page_shows_tags_without_the_hash(pool: PgPool) {
    let token = login(&pool).await;
    let router = super::app(&pool);
    let hostile = "<img src=x onerror=alert(1)>";
    let too_deep = format!("{hostile} #a/b/c/d");
    let cases = [
        ("Water #plants", "Water", vec!["plants"]),
        (
            "Pack #travel the #trip/packing bag",
            "Pack the bag",
            vec!["travel", "trip/packing"],
        ),
        ("Learn C# in room #!", "Learn C# in room #!", vec![]),
        (
            "<b>x</b> #home \"q\"",
            "&lt;b&gt;x&lt;/b&gt; \"q\"",
            vec!["home"],
        ),
        (
            // Not possible through the form: written to the table below.
            too_deep.as_str(),
            "&lt;img src=x onerror=alert(1)&gt; #a/b/c/d",
            vec![],
        ),
    ];
    let mut ids = Vec::new();
    for (text, _, _) in &cases {
        let hostile = *text == too_deep;
        let id = task_template(&pool, if hostile { "later" } else { text }, "").await;
        if hostile {
            sqlx::query("UPDATE task_templates SET text = $2 WHERE public_id = $1::uuid")
                .bind(&id)
                .bind(text)
                .execute(&pool)
                .await
                .unwrap();
        }
        ids.push(id);
    }
    let r = send(&router, Call::get("/templates").session(&token)).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(!r.body.contains("<img src=x"), "raw markup in the body");
    let html = markup(&r.body);
    for ((text, title, names), id) in cases.iter().zip(&ids) {
        let entry = html
            .split(&format!("<span id=\"tt-{id}\" class=\"template-text\">"))
            .nth(1)
            .unwrap_or_else(|| panic!("{text}: no entry in {html}"));
        let entry = entry.split("<span class=\"muted").next().unwrap();
        // `<!>` separates two text nodes.
        let entry = entry.replace("<!>", "");
        let tags: String = names
            .iter()
            .map(|name| format!(" <span class=\"task-tag\">{name}</span>"))
            .collect();
        assert_eq!(entry, format!("{title}{tags}</span>"), "{text}");
    }
    for t in tags(&html) {
        assert!(!t.contains("onerror"), "{t}");
    }

    let mut want: Vec<&str> = cases.iter().map(|(text, _, _)| *text).collect();
    want.sort();
    let stored: Vec<String> = sqlx::query_scalar("SELECT text FROM task_templates")
        .fetch_all(&pool)
        .await
        .unwrap();
    let r = send(&router, api(ListTemplates::PATH, "", &token)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let list: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    let listed = list["tasks"].as_array().unwrap().iter();
    let listed: Vec<String> = listed
        .map(|t| t["text"].as_str().unwrap().to_owned())
        .collect();
    for (what, mut texts) in [("stored", stored), ("list_templates", listed)] {
        texts.sort();
        assert_eq!(texts, want, "{what}");
    }
}

/// TK008 "Rendering": the pane has the Templates link next to the settings
/// icon; `aria-current="page"` only on `/templates`.
#[sqlx::test]
async fn pane_has_the_templates_link(pool: PgPool) {
    let token = login(&pool).await;
    let router = super::app(&pool);
    for (path, current) in [("/", false), ("/settings", false), ("/templates", true)] {
        let r = send(&router, Call::get(path).session(&token)).await;
        let html = markup(&r.body);
        assert_eq!(
            html.matches("class=\"settings-icon templates-icon\"")
                .count(),
            1,
            "{path}"
        );
        let link = tag_with(&html, "templates-icon").unwrap();
        assert!(link.starts_with("a "), "{link}");
        assert_eq!(attr(link, "href"), Some("/templates"));
        assert_eq!(attr(link, "aria-label"), Some("Templates"));
        assert_eq!(
            attr(link, "aria-current") == Some("page"),
            current,
            "{path}: {link}"
        );
        let footer = html.find("class=\"pane-footer\"").expect("footer");
        let at = html.find("templates-icon").unwrap();
        assert!(footer < at, "{path}: in the pane footer");
    }
}

/// DOC001: on every page with the pane its footer has the links to the templates, the
/// documentation and the settings, in this order. The one to `/doc` is there once,
/// leaves the client-side router (`rel="external"`), has a name, a decorative icon,
/// and is never the current page.
#[sqlx::test]
async fn pane_has_the_documentation_link(pool: PgPool) {
    let token = login(&pool).await;
    let router = super::app(&pool);
    for (path, outside) in [
        ("/", 0),
        ("/?view=all", 0),
        // The link in About.
        ("/settings", 1),
        ("/templates", 0),
    ] {
        let r = send(&router, Call::get(path).session(&token)).await;
        assert_eq!(r.status, StatusCode::OK, "{path}");
        let html = markup(&r.body);
        assert_eq!(html.matches("class=\"pane-footer\"").count(), 1, "{path}");
        let (_, footer) = html.split_once("class=\"pane-footer\"").unwrap();
        let footer = footer.split("</div>").next().unwrap();
        let links: Vec<&str> = tags(footer)
            .into_iter()
            .filter(|t| t.starts_with("a "))
            .collect();
        let hrefs: Vec<_> = links.iter().map(|t| attr(t, "href").unwrap()).collect();
        assert_eq!(hrefs, ["/templates", "/doc", "/settings"], "{path}");
        assert_eq!(
            html.matches("href=\"/doc\"").count(),
            1 + outside,
            "{path}: only one in the pane"
        );
        let link = links[1];
        assert_eq!(attr(link, "rel"), Some("external"), "{path}: {link}");
        assert_eq!(attr(link, "aria-label"), Some("Documentation"), "{path}");
        assert!(!link.contains("aria-current"), "{path}: {link}");
        let (_, inside) = footer.split_once(link).unwrap();
        let inside = inside.split("</a>").next().unwrap();
        let svg = tag_with(inside, "svg").expect("the icon");
        assert_eq!(attr(svg, "aria-hidden"), Some("true"), "{path}: {svg}");
        assert_eq!(attr(svg, "focusable"), Some("false"), "{path}: {svg}");
    }
}

/// TK008 "Rendering": the create form has the templates button with its ARIA.
#[sqlx::test]
async fn create_form_has_the_templates_button(pool: PgPool) {
    let token = login(&pool).await;
    let r = send(&super::app(&pool), Call::get("/?view=all").session(&token)).await;
    let html = markup(&r.body);
    let button = tag_with(&html, "id=\"template-button\"").expect("templates button");
    assert!(button.starts_with("button"), "{button}");
    assert_eq!(attr(button, "type"), Some("button"));
    assert!(attr(button, "class").unwrap().contains("template-button"));
    assert!(attr(button, "class").unwrap().contains("icon-button"));
    assert_eq!(attr(button, "aria-label"), Some("Create from template"));
    assert_eq!(attr(button, "aria-haspopup"), Some("menu"));
    assert_eq!(attr(button, "aria-expanded"), Some("false"));
    // Inside the create form, before the calendar button.
    let form = html
        .find("class=\"create-form")
        .or_else(|| html.find("<form"))
        .unwrap();
    assert!(form < html.find("id=\"template-button\"").unwrap());
}

/// TK008: `?notice=from_template` shows "Created from template.".
#[sqlx::test]
async fn from_template_notice_is_shown(pool: PgPool) {
    let token = login(&pool).await;
    let r = send(
        &super::app(&pool),
        Call::get("/?view=all&notice=from_template").session(&token),
    )
    .await;
    let html = markup(&r.body);
    let banner = html.find("class=\"notice-banner\"").expect("notice");
    assert!(html[banner..].contains("Created from template."), "{html}");
}

/// EV002 "Rendering": the event view's header has "Save as template".
#[sqlx::test]
async fn event_header_has_save_as_template(pool: PgPool) {
    let token = login(&pool).await;
    let (_, tag) = insert_tag(&pool, "T").await;
    let ev = event(&pool, "<i>Holiday</i>", &tag).await;
    let r = send(
        &super::app(&pool),
        Call::get(&format!("/?view=event:{ev}")).session(&token),
    )
    .await;
    let html = markup(&r.body);
    let header = html
        .find("<header class=\"event-header\"")
        .expect("event header");
    let end = header + html[header..].find("</header>").unwrap();
    let part = &html[header..end];
    assert!(part.contains("event-template-button"), "{part}");
    assert!(part.contains(">Save as template</button>"), "{part}");
    assert!(part.contains("&lt;i&gt;Holiday&lt;/i&gt;"), "{part}");
    // Not on other views.
    let r = send(&super::app(&pool), Call::get("/?view=all").session(&token)).await;
    assert!(!markup(&r.body).contains("event-template-button"));
}

/// EV002 "Rendering": the create-event dialog has the Template select with
/// "None" first.
#[sqlx::test]
async fn create_event_dialog_has_the_template_select(pool: PgPool) {
    let token = login(&pool).await;
    let r = send(&super::app(&pool), Call::get("/").session(&token)).await;
    let html = markup(&r.body);
    let start = html.find("<dialog aria-label=\"Event\"").expect("dialog");
    let dialog = html[start..].split("</dialog>").next().unwrap();
    let select = tag_with(dialog, "id=\"event-template\"").expect("template select");
    assert!(select.starts_with("select"), "{select}");
    assert!(dialog.contains("<label for=\"event-template\">Template</label>"));
    let at = dialog.find("id=\"event-template\"").unwrap();
    let option = dialog[at..].find("<option").expect("an option");
    assert!(
        dialog[at + option..].starts_with("<option value=\"\""),
        "None first"
    );
    assert!(dialog[at..].contains(">None</option>"));
    assert!(
        at < dialog.find("name=\"event_name\"").unwrap(),
        "at the top"
    );
}
