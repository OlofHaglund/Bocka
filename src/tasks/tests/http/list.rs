//! HTTP tests for `list_tasks` (TK002, VL001), the caching headers, and the set of
//! registered server functions (VL001-A4).

use crate::auth::tests::data::{add, complete_at, date_in};
use crate::storage::file::Storage;
use axum::http::{StatusCode, header};
use leptos::server_fn::ServerFn;

use super::{Call, MALFORMED, invalid_cookies, login, send};
use crate::tasks::api::{CreateTask, ListTasks, SetTaskCompleted};

/// A read-only `list_tasks` call (no `Origin` needed) asking for JSON.
fn list_call(body: impl Into<String>) -> Call<'static> {
    let mut call = Call::post(ListTasks::PATH, body).json();
    call.origin = None;
    call
}

/// TK002-A3, VL001: `list_tasks` without a valid session answers 401, with no
/// rows and no title text, for every kind of invalid cookie.
#[tokio::test]
async fn list_without_a_valid_session_is_401_with_no_rows() {
    let storage = Storage::in_memory();
    add(&storage, "TOPSECRET-TITLE", None, None).await;
    let cookies = invalid_cookies(&storage).await;
    let router = super::app(&storage);
    for cookie in cookies {
        let mut call = list_call("view=all");
        if let Some(c) = &cookie {
            call = call.cookie(c.clone());
        }
        let reply = send(&router, call).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{cookie:?}");
        assert!(!reply.body.contains("TOPSECRET"), "{cookie:?}");
        assert!(
            !reply.body.contains("\"active\""),
            "{cookie:?}: {}",
            reply.body
        );
    }
}

/// TK002: `list_tasks` called with extra fields (`user_id`, `id`, `all=true`)
/// returns the same as without them, in every view.
#[tokio::test]
async fn list_ignores_extra_fields() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    add(&storage, "ALPHA-one", None, None).await;
    add(&storage, "BRAVO-two", None, None).await;
    let router = super::app(&storage);
    for view in ["today", "tomorrow", "all"] {
        let plain = send(&router, list_call(format!("view={view}")).session(&token)).await;
        assert!(
            plain.status.is_success(),
            "{:?} {}",
            plain.status,
            plain.body
        );
        for extra in ["&user_id=1", "&user_id=1&id=1", "&all=true", "&user_id=2"] {
            let reply = send(
                &router,
                list_call(format!("view={view}{extra}")).session(&token),
            )
            .await;
            assert!(!reply.status.is_server_error(), "{:?}", reply.status);
            assert_eq!(reply.status, plain.status, "{view}{extra}");
            assert_eq!(reply.body, plain.body, "{view}{extra}");
        }
    }
    let reply = send(&router, list_call("view=all").session(&token)).await;
    assert!(reply.body.contains("ALPHA-one") && reply.body.contains("BRAVO-two"));
}

/// VL001: the three views return their own tasks as JSON, `today` equals the date
/// in the zone of the `tz` cookie, and the response has `active` and `completed`.
#[tokio::test]
async fn list_returns_the_view_and_todays_date_in_the_zone() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let today = date_in("UTC", 0);
    let tomorrow = date_in("UTC", 1);
    add(&storage, "due-today", Some(&today), None).await;
    add(&storage, "due-tomorrow", Some(&tomorrow), None).await;
    let id = add(&storage, "done-today", Some(&today), None).await;
    complete_at(&storage, id, "now").await;
    let router = super::app(&storage);
    let t = send(&router, list_call("view=today").session(&token)).await;
    assert!(t.status.is_success(), "{}", t.body);
    assert!(t.body.contains("due-today") && !t.body.contains("due-tomorrow"));
    assert!(t.body.contains("done-today"));
    assert!(
        t.body.contains(&format!("\"today\":\"{today}\"")),
        "{}",
        t.body
    );
    let tm = send(&router, list_call("view=tomorrow").session(&token)).await;
    assert!(tm.body.contains("due-tomorrow") && !tm.body.contains("due-today"));
    let all = send(&router, list_call("view=all").session(&token)).await;
    assert!(all.body.contains("due-today") && all.body.contains("due-tomorrow"));

    // The zone of the cookie decides `today`.
    for zone in ["Pacific/Kiritimati", "Etc/GMT+12"] {
        let want = date_in(zone, 0);
        let reply = send(&router, list_call("view=all").session(&token).tz(zone)).await;
        assert!(
            reply.body.contains(&format!("\"today\":\"{want}\"")),
            "{zone}: {}",
            reply.body
        );
    }
}

/// VL001-A3: hostile, duplicate or missing `tz` cookies fall back to UTC: no 500,
/// `today` is the UTC date.
#[tokio::test]
async fn hostile_tz_cookies_fall_back_to_utc() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let utc = date_in("UTC", 0);
    let router = super::app(&storage);
    let long = "A".repeat(4000);
    for tz in [
        "Europe/Nowhere",
        "'; DROP TABLE tasks;--",
        long.as_str(),
        "EST5EDT,M3.2.0,M11.1.0",
        "+99:00",
        "pacific/auckland",
        "",
    ] {
        let reply = send(&router, list_call("view=today").session(&token).tz(tz)).await;
        assert!(
            reply.status.is_success(),
            "{:?}: {:?}",
            tz.len(),
            reply.status
        );
        assert!(
            reply.body.contains(&format!("\"today\":\"{utc}\"")),
            "{:?}",
            tz.len()
        );
    }
    // Two `tz` cookies, in one header and in two headers: no 500.
    for call in [
        list_call("view=today")
            .session(&token)
            .cookie("tz=Asia/Tokyo; tz=Europe/Nowhere"),
        list_call("view=today")
            .session(&token)
            .tz("Asia/Tokyo")
            .tz("Europe/Nowhere"),
    ] {
        let reply = send(&router, call).await;
        assert!(reply.status.is_success(), "{:?}", reply.status);
    }
}

/// VL001-A1, A2: `view` values `Today`, `ALL`, ` all`, `all OR 1=1`, `user:5`,
/// `../..`, `%00`, `<script>`, empty and a long value behave as Today and give no
/// 500.
#[tokio::test]
async fn hostile_view_values_behave_as_today() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let today = date_in("UTC", 0);
    add(&storage, "T-today", Some(&today), None).await;
    add(&storage, "T-nodate", None, None).await;
    let router = super::app(&storage);
    let long = "a".repeat(8000);
    for view in [
        "Today",
        "ALL",
        " all",
        "all OR 1=1",
        "user:5",
        "../..",
        "\0",
        "<script>",
        "",
        "zzz",
        long.as_str(),
    ] {
        let reply = send(
            &router,
            list_call(format!("view={}", super::enc(view))).session(&token),
        )
        .await;
        assert!(
            reply.status.is_success(),
            "{:?}: {:?}",
            view.len(),
            reply.status
        );
        assert!(
            reply.body.contains("T-today") && !reply.body.contains("T-nodate"),
            "{:?}",
            view.len()
        );
    }
}

/// VL001-A2: a 1 MB `view` is stopped by the body limit: a 400 with the fixed
/// text.
#[tokio::test]
async fn oversized_view_is_not_a_server_error() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let reply = send(
        &super::app(&storage),
        list_call(format!("view={}", "a".repeat(1_000_000))).session(&token),
    )
    .await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST);
    assert_eq!(reply.body, MALFORMED);
}

/// VL001-A2: a repeated `view=` field is refused with a 400 and the fixed text: no
/// list is returned.
#[tokio::test]
async fn repeated_view_fields_are_a_bad_request() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    add(&storage, "TOPSECRET-TITLE", None, None).await;
    let reply = send(
        &super::app(&storage),
        list_call("view=all&view=tomorrow").session(&token),
    )
    .await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST);
    assert_eq!(reply.body, MALFORMED);
}

/// TK002-A6: error responses contain no SQL text or row data.
#[tokio::test]
async fn error_responses_leak_nothing() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    add(&storage, "TOPSECRET-TITLE", None, None).await;
    let router = super::app(&storage);
    for call in [
        list_call("view=all"),
        list_call("view=all").session("garbage"),
        list_call("view=all&view=today").session(&token),
        Call::post(CreateTask::PATH, "title=t").session(&token),
    ] {
        let reply = send(&router, call).await;
        let lower = reply.body.to_lowercase();
        for word in [
            "select ",
            "insert ",
            "from tasks",
            "sqlx",
            "postgres",
            "user_id",
            "topsecret",
        ] {
            assert!(!lower.contains(word), "{word}: {}", reply.body);
        }
    }
}

/// TK002-A5, VL001-A5: the authenticated `/` (any query), the redirects of the
/// state-changing functions (success and failure), and the `list_tasks` responses
/// (also anonymous) are `private, no-store`.
#[tokio::test]
async fn private_responses_are_not_cacheable() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let h = add(&storage, "x", None, None).await;
    let router = super::app(&storage);
    let want = "private, no-store";
    for path in [
        "/",
        "/?view=today",
        "/?view=tomorrow",
        "/?view=all",
        "/?view=zzz",
        "/?error=server",
    ] {
        let home = send(&router, Call::get(path).session(&token)).await;
        assert_eq!(home.status, StatusCode::OK, "{path}");
        assert_eq!(home.headers[header::CACHE_CONTROL], want, "{path}");
    }
    let posts = [
        Call::post(CreateTask::PATH, "title=x&due_date=&start_date=&view=today"),
        Call::post(CreateTask::PATH, "title=&due_date=&start_date=&view=today"),
        Call::post(
            SetTaskCompleted::PATH,
            format!("task={h}&completed=true&view=today"),
        ),
        Call::post(SetTaskCompleted::PATH, "task=x&completed=true&view=today"),
    ];
    for call in posts {
        let reply = send(&router, call.session(&token)).await;
        assert_eq!(reply.headers[header::CACHE_CONTROL], want);
    }
    let own = send(&router, list_call("view=all").session(&token)).await;
    assert_eq!(own.headers[header::CACHE_CONTROL], want);
    let anonymous = send(&router, list_call("view=all")).await;
    assert_eq!(anonymous.headers[header::CACHE_CONTROL], want);
    let logged_out = send(&router, Call::get("/")).await;
    assert_eq!(logged_out.headers[header::CACHE_CONTROL], want);
}

/// TK002: logged-out `GET /` still redirects to `/login`.
#[tokio::test]
async fn logged_out_home_redirects_to_login() {
    let storage = Storage::in_memory();
    super::login(&storage).await; // sets the password, so the instance is set up
    let reply = send(&super::app(&storage), Call::get("/")).await;
    assert!(super::redirects_to(&reply, "/login"), "{:?}", reply.status);
}

/// VL001-A4, VL002, TA001: the registered server functions of the task area are
/// exactly the specified ones (nothing for listing or editing views and
/// tags), and no route with such names answers.
#[tokio::test]
async fn no_server_function_or_route_for_inactive_pane_controls() {
    let storage = Storage::in_memory();
    let router = super::app(&storage);
    let paths: Vec<String> = leptos::server_fn::axum::server_fn_paths()
        .map(|(p, _)| p.to_string())
        .collect();
    assert!(paths.iter().any(|p| p == ListTasks::PATH), "{paths:?}");
    let specified = [
        "create_task",
        "set_task_completed",
        "list_tasks",
        "get_task_detail",
        "update_task_title",
        "update_task_description",
        "update_task_dates",
        "add_task_tag",
        "remove_task_tag",
        "search_tags",
        "create_view",
        "create_event",
        "list_recurring_tasks",
        "delete_task",
        "undo_delete_task",
        "delete_view",
        "delete_event",
        // TK008, EV002: templates.
        "list_templates",
        "list_task_choices",
        "create_task_from_template",
        "save_task_template",
        "save_event_template",
        "save_task_as_template",
        "save_event_as_template",
        "delete_template",
        // EV001 phases.
        "set_task_event_phase",
        // TK009 subtasks.
        "create_subtask",
        // TK010 connecting a subtask.
        "set_task_parent",
        "list_parent_candidates",
        // TK011 delaying.
        "delay_task",
        // TK012 actions.
        "save_task_actions",
        // TK013 timers.
        "start_timer",
        "stop_timer",
        "list_timers",
        // VL004 pinning.
        "set_pinned",
        // VL005 editing a view.
        "get_view",
        "update_view",
        // EV003 editing an event.
        "get_event",
        "update_event",
        // EV005 removing old events.
        "list_old_events",
        "delete_old_events",
        // TA004 renaming and deleting a tag.
        "get_tag_usage",
        "rename_tag",
        "delete_tag",
        // TK016 old completed tasks.
        "list_completed",
        "set_keep_completed",
        "reopen_task",
        // TK017 the order.
        "move_task",
    ];
    for p in &paths {
        let name = p
            .trim_start_matches("/api/")
            .trim_end_matches(|c: char| c.is_ascii_digit());
        assert!(!name.contains("setting"), "unexpected server function {p}");
        if ["task", "tag", "view", "pin", "event", "timer"]
            .iter()
            .any(|k| name.contains(k))
        {
            assert!(specified.contains(&name), "unexpected server function {p}");
        }
    }
    for name in specified {
        assert!(
            paths.iter().any(|p| p.starts_with(&format!("/api/{name}"))),
            "missing server function {name}"
        );
    }
    let token = login(&storage).await;
    for name in [
        "pin_view",
        "unpin_view",
        "list_views",
        "list_tags",
        "create_tag",
        "delete_view",
        "delete_tag",
        "rename_tag",
        "update_view",
        "delete_task",
    ] {
        let path = format!("/api/{name}");
        for call in [
            Call::post(&path, "name=x").session(&token),
            Call::get(&path).session(&token),
        ] {
            let reply = send(&router, call).await;
            assert!(
                reply.status.is_client_error() || reply.status.is_redirection(),
                "{path}: {:?}",
                reply.status
            );
            assert!(!reply.status.is_success(), "{path}");
        }
    }
}
