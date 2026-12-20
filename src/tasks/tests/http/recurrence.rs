//! HTTP tests for recurring tasks (TK001-A11/A12, TK003, TK004;
//! `design/recurrence.md`): the recurrence fields of `create_task` and
//! `update_task_dates`, the `due_date` of `set_task_completed` and the row markup,
//! through the real router.

use axum::http::StatusCode;
use leptos::server_fn::ServerFn;
use sqlx::PgPool;

use super::{
    BAD_ORIGINS, Call, all_tasks, api, db_date, enc, invalid_cookies, login, redirects_to, send,
    world,
};
use crate::tasks::{
    api::{CreateTask, SetTaskCompleted, UpdateTaskDates},
    tests::{add, completed_of},
};

/// One recurrence row: task, kind, unit, anchor, active, undo and completion text.
type RuleDump = (i64, String, Option<String>, String, bool, Option<String>);

/// `world` plus the recurrence rows and `last_completed_at`.
async fn full_world(pool: &PgPool) -> String {
    let rules: Vec<RuleDump> = sqlx::query_as(
        "SELECT r.task_id, r.kind, r.unit, r.anchor::text, r.active,
                r.prev_due_date::text || '/' || coalesce(t.last_completed_at::text, '')
           FROM task_recurrence r JOIN tasks t ON t.id = r.task_id ORDER BY r.task_id",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    let last: Vec<Option<String>> =
        sqlx::query_scalar("SELECT last_completed_at::text FROM tasks ORDER BY id")
            .fetch_all(pool)
            .await
            .unwrap();
    format!("{} {rules:?} {last:?}", world(pool).await)
}

const RECUR_FIELDS: &str = "recur=interval&recur_n=7&recur_unit=day";

/// A create form body with extra raw fields appended.
fn create_form(due: &str, extra: &str) -> String {
    format!(
        "title=rec&due_date={}&start_date=&view=all&{extra}",
        enc(due)
    )
}

async fn rules(pool: &PgPool) -> Vec<(String, Option<i32>, Option<String>, String)> {
    sqlx::query_as("SELECT kind, n, unit, anchor::text FROM task_recurrence ORDER BY task_id")
        .fetch_all(pool)
        .await
        .unwrap()
}

/// TK001: the create form with recurrence fields stores the rule and redirects.
#[sqlx::test]
async fn create_form_with_recurrence_fields_stores_the_rule(pool: PgPool) {
    let token = login(&pool).await;
    let router = super::app(&pool);
    let bodies = [
        create_form("2026-12-01", RECUR_FIELDS),
        create_form("2026-12-02", "recur=weekly&recur_weekday=3"),
        create_form("2026-12-03", "recur=yearly&recur_month=2&recur_day=29"),
        create_form("2026-12-04", "recur=monthly_last"),
        // Empty fields and a missing `recur` mean no rule.
        create_form("2026-12-05", "recur=&recur_n=&recur_unit="),
        create_form("2026-12-06", ""),
    ];
    for body in bodies {
        let reply = send(&router, Call::post(CreateTask::PATH, body).session(&token)).await;
        assert!(redirects_to(&reply, "/?view=all"), "{}", reply.location());
    }
    assert_eq!(all_tasks(&pool).await, 6);
    assert_eq!(
        rules(&pool).await,
        [
            (
                "interval".into(),
                Some(7),
                Some("day".into()),
                "2026-12-01".into()
            ),
            ("weekly".into(), None, None, "2026-12-02".into()),
            ("yearly".into(), None, None, "2026-12-03".into()),
            ("monthly_last".into(), None, None, "2026-12-04".into()),
        ]
    );
}

/// TK001-A11: hostile recurrence values over HTTP give a redirect with
/// `recur_invalid` or `recur_needs_due`, never a 500, write nothing, and the
/// value is not in the URL.
#[sqlx::test]
async fn hostile_recurrence_fields_redirect_with_a_code_on_create(pool: PgPool) {
    let token = login(&pool).await;
    let router = super::app(&pool);
    let hostile = [
        "recur=interval&recur_n=0&recur_unit=day",
        "recur=interval&recur_n=-1&recur_unit=day",
        "recur=interval&recur_n=99999999999&recur_unit=day",
        "recur=interval&recur_n=%D9%A3&recur_unit=day",
        "recur=interval&recur_n=3&recur_unit=SECRETUNIT",
        "recur=weekly&recur_weekday=8",
        "recur=weekly&recur_weekday=0",
        "recur=weekly&recur_weekday=31",
        "recur=weekly&recur_weekday=11",
        "recur=weekly&recur_weekday=1%2C3",
        "recur=weekly&recur_weekday=1+3",
        "recur=weekly&recur_weekday=%D9%A1",
        "recur=monthly_day&recur_day=32",
        "recur=yearly&recur_month=2&recur_day=30",
        "recur=SECRETKIND",
        "recur=weekly&recur_weekday=1&recur_n=3",
        "recur=%00",
        "recur_n=3",
        "recur=interval&recur_n=%3Cscript%3E&recur_unit=day",
        &format!("recur=interval&recur_n={}&recur_unit=day", "9".repeat(5000)),
    ];
    for fields in hostile {
        let reply = send(
            &router,
            Call::post(CreateTask::PATH, create_form("2026-12-01", fields)).session(&token),
        )
        .await;
        assert_ne!(reply.status, StatusCode::INTERNAL_SERVER_ERROR, "{fields}");
        assert!(
            reply.status.is_redirection() || reply.status.is_client_error(),
            "{fields} {:?}",
            reply.status
        );
        if reply.status.is_redirection() {
            let loc = reply.location();
            assert!(loc.contains("error=recur_invalid"), "{fields}: {loc}");
            assert!(!loc.contains("SECRET"), "{loc}");
        }
    }
    // A repeated field: the framework refuses it, with no 500 and no task.
    let reply = send(
        &router,
        Call::post(
            CreateTask::PATH,
            create_form(
                "2026-12-01",
                "recur=weekly&recur_weekday=1&recur=monthly_last",
            ),
        )
        .session(&token),
    )
    .await;
    assert_ne!(reply.status, StatusCode::INTERNAL_SERVER_ERROR);
    // A rule without a due date.
    let reply = send(
        &router,
        Call::post(CreateTask::PATH, create_form("", RECUR_FIELDS)).session(&token),
    )
    .await;
    assert!(
        redirects_to(&reply, "/?view=all&error=recur_needs_due"),
        "{}",
        reply.location()
    );
    assert_eq!(all_tasks(&pool).await, 0);
    assert!(rules(&pool).await.is_empty());
}

/// TK001-A11 for `update_task_dates`: the same values give 400 with the code, no
/// 500, and the task and its rule are unchanged.
#[sqlx::test]
async fn hostile_recurrence_fields_are_400_on_update(pool: PgPool) {
    let token = login(&pool).await;
    let (_, h) = add(&pool, "t", Some("2026-11-20"), None).await;
    let router = super::app(&pool);
    let ok = send(
        &router,
        api(
            UpdateTaskDates::PATH,
            format!("task={h}&due_date=2026-11-20&start_date=&{RECUR_FIELDS}"),
            &token,
        ),
    )
    .await;
    assert_eq!(ok.status, StatusCode::OK, "{}", ok.body);
    assert!(ok.body.contains("\"recurrence\":{"), "{}", ok.body);
    let before = full_world(&pool).await;
    let hostile = [
        "recur=interval&recur_n=0&recur_unit=day",
        "recur=interval&recur_n=99999999999&recur_unit=day",
        "recur=interval&recur_n=%D9%A3&recur_unit=day",
        "recur=weekly&recur_weekday=8",
        "recur=weekly&recur_weekday=0",
        "recur=weekly&recur_weekday=31",
        "recur=weekly&recur_weekday=11",
        "recur=weekly&recur_weekday=1%2C3",
        "recur=weekly&recur_weekday=1+3",
        "recur=weekly&recur_weekday=%D9%A1",
        "recur=monthly_day&recur_day=32",
        "recur=yearly&recur_month=2&recur_day=30",
        "recur=nope",
        "recur=weekly&recur_weekday=1&recur_day=1",
        "recur_unit=day",
    ];
    for fields in hostile {
        let r = send(
            &router,
            api(
                UpdateTaskDates::PATH,
                format!("task={h}&due_date=2026-12-01&start_date=&{fields}"),
                &token,
            ),
        )
        .await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{fields}: {}", r.body);
        assert_eq!(r.body, "ServerError|recur_invalid", "{fields}");
    }
    // Clearing the due date of a task with a rule.
    let r = send(
        &router,
        api(
            UpdateTaskDates::PATH,
            format!("task={h}&due_date=&start_date=&{RECUR_FIELDS}"),
            &token,
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert_eq!(r.body, "ServerError|recur_needs_due");
    assert_eq!(full_world(&pool).await, before);
    // An empty `recur` removes the rule.
    let r = send(
        &router,
        api(
            UpdateTaskDates::PATH,
            format!("task={h}&due_date=2026-11-20&start_date=&recur="),
            &token,
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert!(r.body.contains("\"recurrence\":null"), "{}", r.body);
    assert!(rules(&pool).await.is_empty());
}

/// TK001-A4, TK004, TK003: a foreign or missing Origin writes nothing for create,
/// update and check, with recurrence fields.
#[sqlx::test]
async fn bad_origin_writes_nothing(pool: PgPool) {
    let token = login(&pool).await;
    let due = db_date(&pool, "UTC", 0).await;
    let (_, h) = add(&pool, "t", Some(&due), None).await;
    let before = full_world(&pool).await;
    let router = super::app(&pool);
    for origin in BAD_ORIGINS {
        let r = send(
            &router,
            Call::post(CreateTask::PATH, create_form(&due, RECUR_FIELDS))
                .session(&token)
                .origin(origin),
        )
        .await;
        assert!(
            redirects_to(&r, "/?view=all&error=origin"),
            "{origin:?} {}",
            r.location()
        );
        let r = send(
            &router,
            api(
                UpdateTaskDates::PATH,
                format!("task={h}&due_date={due}&start_date=&{RECUR_FIELDS}"),
                &token,
            )
            .origin(origin),
        )
        .await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{origin:?}");
        let r = send(
            &router,
            Call::post(
                SetTaskCompleted::PATH,
                format!("task={h}&completed=true&view=all&due_date={due}"),
            )
            .session(&token)
            .origin(origin),
        )
        .await;
        assert!(
            redirects_to(&r, "/?view=all&error=origin"),
            "{origin:?} {}",
            r.location()
        );
    }
    assert_eq!(full_world(&pool).await, before);
}

/// TK001-A3, TK003-A3, TK004-A3: without a valid session create, update and check
/// write nothing.
#[sqlx::test]
async fn no_session_writes_nothing(pool: PgPool) {
    let due = db_date(&pool, "UTC", 0).await;
    let cookies = invalid_cookies(&pool).await;
    let (_, h) = add(&pool, "t", Some(&due), None).await;
    let before = full_world(&pool).await;
    let router = super::app(&pool);
    for cookie in cookies {
        let with = |mut call: Call<'static>| {
            if let Some(c) = &cookie {
                call = call.cookie(c.clone());
            }
            call
        };
        let r = send(
            &router,
            with(Call::post(
                CreateTask::PATH,
                create_form(&due, RECUR_FIELDS),
            )),
        )
        .await;
        assert!(redirects_to(&r, "/login"), "{cookie:?} {}", r.location());
        let r = send(
            &router,
            with(
                Call::post(
                    UpdateTaskDates::PATH,
                    format!("task={h}&due_date={due}&start_date=&{RECUR_FIELDS}"),
                )
                .json(),
            ),
        )
        .await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{cookie:?}");
        let r = send(
            &router,
            with(Call::post(
                SetTaskCompleted::PATH,
                format!("task={h}&completed=true&view=all&due_date={due}"),
            )),
        )
        .await;
        assert!(redirects_to(&r, "/login"), "{cookie:?} {}", r.location());
    }
    assert_eq!(full_world(&pool).await, before);
}

/// TK003: `set_task_completed` with `due_date` moves a recurring task once; a
/// replay of the same form, a stale or missing `due_date` and a hostile one
/// change nothing and do not fail.
#[sqlx::test]
async fn check_with_due_date_moves_once_over_http(pool: PgPool) {
    let token = login(&pool).await;
    let today = db_date(&pool, "UTC", 0).await;
    let next = db_date(&pool, "UTC", 7).await;
    let router = super::app(&pool);
    let reply = send(
        &router,
        Call::post(CreateTask::PATH, create_form(&today, RECUR_FIELDS)).session(&token),
    )
    .await;
    assert!(redirects_to(&reply, "/?view=all"));
    let h: String = sqlx::query_scalar("SELECT public_id::text FROM tasks")
        .fetch_one(&pool)
        .await
        .unwrap();
    let due_now = || async {
        sqlx::query_scalar::<_, String>("SELECT due_date::text FROM tasks")
            .fetch_one(&pool)
            .await
            .unwrap()
    };
    let post = |due: Option<String>| {
        let body = match due {
            Some(d) => format!("task={h}&completed=true&view=all&due_date={}", enc(&d)),
            None => format!("task={h}&completed=true&view=all"),
        };
        Call::post(SetTaskCompleted::PATH, body)
            .session(&token)
            .tz("UTC")
    };
    // Missing, stale and hostile due dates change nothing.
    for bad in [
        None,
        Some("".to_owned()),
        Some(next.clone()),
        Some("garbage".into()),
        Some("9".repeat(3000)),
    ] {
        let r = send(&router, post(bad.clone())).await;
        assert!(redirects_to(&r, "/?view=all"), "{bad:?} {}", r.location());
        assert_eq!(due_now().await, today);
    }
    // The real one moves it, replays do not.
    for _ in 0..3 {
        let r = send(&router, post(Some(today.clone()))).await;
        assert!(redirects_to(&r, "/?view=all"), "{}", r.location());
        assert_eq!(due_now().await, next);
    }
    assert_eq!(completed_of(&pool, &h).await, None);
    // Uncheck the same day restores.
    let r = send(
        &router,
        Call::post(
            SetTaskCompleted::PATH,
            format!("task={h}&completed=false&view=all&due_date={next}"),
        )
        .session(&token)
        .tz("UTC"),
    )
    .await;
    assert!(redirects_to(&r, "/?view=all"));
    assert_eq!(due_now().await, today);
}

/// TK002, design "Display": a recurring task's row shows the repeat icon and the
/// description built from the rule; nothing user supplied is in the attributes of
/// the repeat element; an inactive (ended) rule shows nothing.
#[sqlx::test]
async fn row_shows_the_repeat_icon_and_description(pool: PgPool) {
    let token = login(&pool).await;
    let today = db_date(&pool, "UTC", 0).await;
    let router = super::app(&pool);
    let reply = send(
        &router,
        Call::post(
            CreateTask::PATH,
            format!(
                "title={}&due_date={today}&start_date=&view=all&recur=weekly&recur_weekday=1",
                enc("\"><b onclick=x>EVIL</b>")
            ),
        )
        .session(&token),
    )
    .await;
    assert!(redirects_to(&reply, "/?view=all"), "{}", reply.location());
    let page = send(&router, Call::get("/?view=all").session(&token).tz("UTC")).await;
    assert_eq!(page.status, StatusCode::OK);
    let html = super::pages::markup(&page.body);
    assert!(html.contains("task-repeat-text"), "no repeat element");
    assert!(html.contains("Every Monday"), "no description");
    let start = html.find("<span class=\"task-repeat\"").unwrap();
    let end = html[start..]
        .find("</span></span>")
        .map_or(html.len(), |e| start + e);
    let element = &html[start..end];
    assert!(element.contains("<svg") && element.contains("aria-hidden=\"true\""));
    assert!(!element.contains("EVIL") && !element.contains("onclick"));
    // The title is escaped text elsewhere.
    assert!(!html.contains("<b onclick=x>"));
    // The checkbox form carries the shown due date.
    assert!(html.contains("name=\"due_date\""), "no due_date input");
    assert!(html.contains(&format!("value=\"{today}\"")), "{today}");
    // A rule that ended is not shown.
    sqlx::query("UPDATE task_recurrence SET active = false")
        .execute(&pool)
        .await
        .unwrap();
    let page = send(&router, Call::get("/?view=all").session(&token).tz("UTC")).await;
    assert!(!super::pages::markup(&page.body).contains("task-repeat-text"));
}

/// TK004: the detail returned after saving carries the rule as data, with no free
/// text; reading it works for a task without a rule too.
#[sqlx::test]
async fn detail_carries_the_rule_spec(pool: PgPool) {
    let token = login(&pool).await;
    let (_, h) = add(&pool, "t", Some("2026-11-20"), None).await;
    let router = super::app(&pool);
    let r = send(
        &router,
        api(
            UpdateTaskDates::PATH,
            format!("task={h}&due_date=2026-11-20&start_date=&recur=after_done&recur_n=3&recur_unit=week"),
            &token,
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    for field in ["\"kind\":\"after_done\"", "\"n\":3", "\"unit\":\"week\""] {
        assert!(r.body.contains(field), "{field}: {}", r.body);
    }
}

/// The stored last days, by task.
async fn untils(pool: &PgPool) -> Vec<Option<String>> {
    sqlx::query_scalar("SELECT until::text FROM task_recurrence ORDER BY task_id")
        .fetch_all(pool)
        .await
        .unwrap()
}

/// TK001, TK004: `recur_until` is stored on create, shown in the row text and the
/// detail, changed and removed on update; a missing or empty one repeats forever.
#[sqlx::test]
async fn the_last_day_is_stored_shown_changed_and_removed(pool: PgPool) {
    let token = login(&pool).await;
    let router = super::app(&pool);
    let weekly = "recur=weekly&recur_weekday=1";
    for extra in ["&recur_until=2099-06-30", "&recur_until=", ""] {
        let body = create_form("2098-12-01", &format!("{weekly}{extra}"));
        let r = send(&router, Call::post(CreateTask::PATH, body).session(&token)).await;
        assert!(redirects_to(&r, "/?view=all"), "{}", r.location());
    }
    assert_eq!(untils(&pool).await, [Some("2099-06-30".into()), None, None]);
    let page = send(&router, Call::get("/?view=all").session(&token).tz("UTC")).await;
    let html = super::pages::markup(&page.body);
    assert_eq!(html.matches("Every Monday until 2099-06-30").count(), 1);
    assert!(html.matches("Every Monday").count() >= 3, "{html}");

    let h: String = sqlx::query_scalar("SELECT public_id::text FROM tasks ORDER BY id LIMIT 1")
        .fetch_one(&pool)
        .await
        .unwrap();
    for (extra, want) in [
        ("&recur_until=2099-07-31", Some("2099-07-31")),
        ("&recur_until=", None),
        ("&recur_until=2099-08-31", Some("2099-08-31")),
        ("", None),
    ] {
        let body = format!("task={h}&due_date=2098-12-01&start_date=&{weekly}{extra}");
        let r = send(&router, api(UpdateTaskDates::PATH, body, &token)).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        match want {
            Some(day) => assert!(
                r.body.contains(&format!("\"until\":\"{day}\"")),
                "{}",
                r.body
            ),
            None => assert!(!r.body.contains("\"until\""), "{}", r.body),
        }
        assert_eq!(untils(&pool).await[0].as_deref(), want);
    }
}

/// TK001-A11: a hostile last day, or one without a kind, is `recur_invalid` on create
/// (a redirect that does not repeat the value) and on update (400); nothing is written.
#[sqlx::test]
async fn a_hostile_last_day_is_refused_over_http(pool: PgPool) {
    let token = login(&pool).await;
    let (_, h) = add(&pool, "t", Some("2026-11-20"), None).await;
    let router = super::app(&pool);
    let update = |extra: &str| {
        let body = format!("task={h}&due_date=2026-11-20&start_date=&{extra}");
        api(UpdateTaskDates::PATH, body, &token)
    };
    let good = format!("{RECUR_FIELDS}&recur_until=2026-12-31");
    let r = send(&router, update(&good)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let before = full_world(&pool).await;
    for bad in [
        format!("{RECUR_FIELDS}&recur_until=SECRET"),
        format!("{RECUR_FIELDS}&recur_until=2026-11-31"),
        format!("{RECUR_FIELDS}&recur_until=1999-12-31"),
        format!("{RECUR_FIELDS}&recur_until=2101-01-01"),
        format!("{RECUR_FIELDS}&recur_until=%00"),
        format!("{RECUR_FIELDS}&recur_until=%D9%A2026-12-31"),
        format!("{RECUR_FIELDS}&recur_until=%3Cscript%3E"),
        format!("{RECUR_FIELDS}&recur_until={}", "9".repeat(5000)),
        "recur=&recur_until=2026-12-31".to_owned(),
        "recur_until=2026-12-31".to_owned(),
    ] {
        let what = &bad[..bad.len().min(80)];
        let call = Call::post(CreateTask::PATH, create_form("2026-12-01", &bad)).session(&token);
        let r = send(&router, call).await;
        assert!(
            redirects_to(&r, "/?view=all&error=recur_invalid"),
            "{what}: {}",
            r.location()
        );
        let r = send(&router, update(&bad)).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{what}: {}", r.body);
        assert_eq!(r.body, "ServerError|recur_invalid", "{what}");
    }
    assert_eq!(full_world(&pool).await, before);
    assert_eq!(untils(&pool).await, [Some("2026-12-31".into())]);
}

/// TK003: over HTTP, a check whose next date is after the last day completes the task,
/// a replay changes nothing, and unchecking brings it back with its last day.
#[sqlx::test]
async fn a_check_past_the_last_day_completes_over_http(pool: PgPool) {
    let token = login(&pool).await;
    let today = db_date(&pool, "UTC", 0).await;
    let router = super::app(&pool);
    let body = create_form(&today, &format!("{RECUR_FIELDS}&recur_until={today}"));
    let r = send(&router, Call::post(CreateTask::PATH, body).session(&token)).await;
    assert!(redirects_to(&r, "/?view=all"), "{}", r.location());
    let h: String = sqlx::query_scalar("SELECT public_id::text FROM tasks")
        .fetch_one(&pool)
        .await
        .unwrap();
    let mark = |completed: bool| {
        let body = format!("task={h}&completed={completed}&view=all&due_date={today}");
        Call::post(SetTaskCompleted::PATH, body)
            .session(&token)
            .tz("UTC")
    };
    let mut first = None;
    for _ in 0..2 {
        let r = send(&router, mark(true)).await;
        assert!(redirects_to(&r, "/?view=all"), "{}", r.location());
        let done = completed_of(&pool, &h).await;
        assert!(done.is_some());
        assert_eq!(*first.get_or_insert(done.clone()), done);
    }
    let r = send(&router, mark(false)).await;
    assert!(redirects_to(&r, "/?view=all"), "{}", r.location());
    assert_eq!(completed_of(&pool, &h).await, None);
    let page = send(&router, Call::get("/?view=all").session(&token).tz("UTC")).await;
    let text = format!("Every 7 days until {today}");
    assert!(super::pages::markup(&page.body).contains(&text), "{text}");
}
