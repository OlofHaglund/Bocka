//! HTTP tests for the "Completed tasks" section of the settings (TK016): the page,
//! escaping, and `list_completed`, `set_keep_completed`, `reopen_task` and deleting with
//! Undo through the real router (session, Origin, wrong input, limits). The rules with
//! an injected clock are in `tests/completed.rs`, the browser in
//! `scripts/browser-test.py`. Times here are relative to the database clock.

use axum::http::{StatusCode, header};
use leptos::server_fn::ServerFn;
use serde_json::Value;
use sqlx::PgPool;

use super::{
    BAD_ORIGINS, Call, api, db_date, enc, invalid_cookies, login,
    pages::{attr, markup, tags},
    send, world,
};
use crate::tasks::{
    completed_api::{ListCompleted, ReopenTask, SetKeepCompleted},
    delete_api::{DeleteTask, UndoDeleteTask},
    tests::insert_tag,
};

/// Inserts a task checked `ago` before the database's now (SQL interval; `None`:
/// open) and returns its handle.
async fn put(pool: &PgPool, title: &str, ago: Option<&str>) -> String {
    sqlx::query_scalar(
        "INSERT INTO tasks (title, created_at, completed_at)
         VALUES ($1, now() - interval '400 days', now() - $2::text::interval)
         RETURNING public_id::text",
    )
    .bind(title)
    .bind(ago)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// The content of the "Completed tasks" section of `/settings`.
async fn section(router: &axum::Router, token: &str) -> String {
    let r = send(router, Call::get("/settings").session(token)).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.headers[header::CACHE_CONTROL], "private, no-store");
    let html = markup(&r.body);
    let (_, section) = html
        .split_once("<section aria-labelledby=\"completed-heading\"")
        .expect("the section");
    section.split("</section>").next().unwrap().to_owned()
}

/// The setting stored in the instance.
async fn keep(pool: &PgPool) -> String {
    sqlx::query_scalar("SELECT keep_completed FROM instance WHERE id = 1")
        .fetch_one(pool)
        .await
        .unwrap()
}

/// `list_completed` as JSON.
async fn listed(router: &axum::Router, token: &str) -> Value {
    let r = send(router, api(ListCompleted::PATH, "", token)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    serde_json::from_str(&r.body).unwrap()
}

/// The titles in a `list_completed` answer.
fn titles(list: &Value) -> Vec<String> {
    list["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["title"].as_str().unwrap().to_owned())
        .collect()
}

/// The section has the setting (One month by default, then what was chosen), the
/// list in a details element with Uncheck and Delete for every task, and no open or old
/// task.
#[sqlx::test]
async fn the_section_has_the_setting_and_the_list(pool: PgPool) {
    let token = login(&pool).await;
    let router = super::app(&pool);
    let empty = section(&router, &token).await;
    assert!(empty.contains(">Completed tasks</h2>"), "{empty}");
    assert!(empty.contains("No completed tasks."), "{empty}");
    put(&pool, "Recent one", Some("1 day")).await;
    put(&pool, "Old one", Some("40 days")).await;
    put(&pool, "Open one", None).await;
    let part = section(&router, &token).await;
    let select = tags(&part)
        .into_iter()
        .find(|t| attr(t, "id") == Some("keep-completed"))
        .expect("the select");
    assert!(select.starts_with("select"), "{select}");
    assert!(part.contains("for=\"keep-completed\""));
    let selected: Vec<&str> = tags(&part)
        .into_iter()
        .filter(|t| t.starts_with("option") && t.contains("selected"))
        .collect();
    assert_eq!(selected.len(), 1, "{part}");
    assert_eq!(attr(selected[0], "value"), Some("month"));
    assert!(part.contains("<details"), "{part}");
    assert!(part.contains("Completed in the last month"), "{part}");
    assert!(part.contains("Recent one"), "{part}");
    assert!(
        !part.contains("Old one") && !part.contains("Open one"),
        "{part}"
    );
    assert_eq!(part.matches(">Uncheck</button>").count(), 1);
    assert_eq!(part.matches(">Delete</button>").count(), 1);
    // With Never: the old one too, and the other option is selected.
    let r = send(&router, api(SetKeepCompleted::PATH, "keep=never", &token)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let part = section(&router, &token).await;
    let selected: Vec<&str> = tags(&part)
        .into_iter()
        .filter(|t| t.starts_with("option") && t.contains("selected"))
        .collect();
    assert_eq!(selected.len(), 1, "{part}");
    assert_eq!(attr(selected[0], "value"), Some("never"));
    assert!(part.contains("All completed tasks"), "{part}");
    assert!(part.contains("Old one") && part.contains("Recent one"));
    assert!(!part.contains("Open one"));
}

/// TK016-A4 and escaping: hostile titles and tag names are text in the section, never
/// markup or attributes.
#[sqlx::test]
async fn hostile_titles_are_text_in_the_section(pool: PgPool) {
    let token = login(&pool).await;
    let router = super::app(&pool);
    let parent = put(&pool, "<b>parent</b>", None).await;
    for title in [
        "<img src=x onerror=alert(1)>",
        "\" onmouseover=alert(1) x=\"",
        "</li></ul></details></section><script>alert(1)</script>",
    ] {
        put(&pool, title, Some("1 hour")).await;
    }
    sqlx::query(
        "UPDATE tasks SET parent_id = (SELECT id FROM tasks WHERE public_id = $1::uuid)
          WHERE title LIKE '%onmouseover%'",
    )
    .bind(&parent)
    .execute(&pool)
    .await
    .unwrap();
    let part = section(&router, &token).await;
    assert!(
        part.contains("&lt;img src=x onerror=alert(1)&gt;"),
        "{part}"
    );
    assert!(part.contains("&lt;b&gt;parent&lt;/b&gt;"), "{part}");
    assert_eq!(part.matches(">Uncheck</button>").count(), 3);
    let r = send(&router, Call::get("/settings").session(&token)).await;
    let html = markup(&r.body);
    assert!(!html.contains("<img src=x") && !r.body.contains("<script>alert"));
    assert!(!html.contains("<b>parent"));
    for t in tags(&html) {
        assert!(!t.contains("alert(1)"), "{t}");
    }
}

/// `design/tags.md` "Showing tags": the section shows the tags of a task by their
/// names without `#`, sub tags with the full name, each with the outline of a tag.
/// TK016-A4: a hostile name is text.
#[sqlx::test]
async fn tags_are_shown_without_the_hash(pool: PgPool) {
    let token = login(&pool).await;
    let router = super::app(&pool);
    let hostile = "<img src=x onerror=alert(1)>";
    let task = super::sub_tags::tagged(&pool, "Tagged one", &["work/client", "Home"]).await;
    let (tag, _) = insert_tag(&pool, hostile).await;
    sqlx::query(
        "WITH t AS (UPDATE tasks SET completed_at = now() - interval '1 hour'
                     WHERE public_id = $1::uuid RETURNING id)
         INSERT INTO task_tags (task_id, tag_id) SELECT id, $2 FROM t",
    )
    .bind(&task)
    .bind(tag)
    .execute(&pool)
    .await
    .unwrap();
    let part = section(&router, &token).await;
    let shown: Vec<&str> = part
        .split("<span class=\"task-tag\">")
        .skip(1)
        .map(|rest| rest.split("</span>").next().unwrap())
        .collect();
    assert_eq!(
        shown,
        ["&lt;img src=x onerror=alert(1)&gt;", "Home", "work/client"]
    );
    assert!(!part.contains('#'), "{part}");
    for t in tags(&part) {
        assert!(!t.contains("onerror"), "{t}");
    }
}

/// `list_completed` needs no Origin, is not cached, and gives the completed tasks of the
/// month newest first with the day in the browser's zone; never open or old ones.
#[sqlx::test]
async fn listing_over_http(pool: PgPool) {
    let token = login(&pool).await;
    let router = super::app(&pool);
    let handle = put(&pool, "newer", Some("1 minute")).await;
    put(&pool, "older", Some("3 days")).await;
    put(&pool, "too old", Some("32 days")).await;
    put(&pool, "open", None).await;
    let r = send(&router, api(ListCompleted::PATH, "", &token).origin(None)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.headers[header::CACHE_CONTROL], "private, no-store");
    let list: Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(titles(&list), ["newer", "older"]);
    assert_eq!(list["keep"], "month");
    assert_eq!(list["more"], false);
    assert_eq!(list["tasks"][0]["id"], handle.as_str());
    for zone in ["Pacific/Pago_Pago", "Pacific/Kiritimati"] {
        // A minute ago may still be yesterday at midnight; compare with both.
        let r = send(&router, api(ListCompleted::PATH, "", &token).tz(zone)).await;
        let list: Value = serde_json::from_str(&r.body).unwrap();
        let day = list["tasks"][0]["completed_on"]
            .as_str()
            .unwrap()
            .to_owned();
        let today = db_date(&pool, zone, 0).await;
        let yesterday = db_date(&pool, zone, -1).await;
        assert!(day == today || day == yesterday, "{zone}: {day}");
        assert_eq!(list["today"], today.as_str(), "{zone}");
    }
}

/// `set_keep_completed` stores the two values and refuses anything else with
/// `keep_invalid`, changing nothing.
#[sqlx::test]
async fn setting_over_http(pool: PgPool) {
    let token = login(&pool).await;
    let router = super::app(&pool);
    for value in ["never", "month", "never"] {
        let r = send(
            &router,
            api(SetKeepCompleted::PATH, format!("keep={value}"), &token),
        )
        .await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        assert_eq!(r.headers[header::CACHE_CONTROL], "private, no-store");
        assert_eq!(keep(&pool).await, value);
    }
    for bad in ["", "Month", "week", "never ", "<b>", "month&keep=never"] {
        let body = format!("keep={}", enc(bad));
        let r = send(&router, api(SetKeepCompleted::PATH, body, &token)).await;
        assert_eq!(
            (r.status, r.body.as_str()),
            (StatusCode::BAD_REQUEST, "ServerError|keep_invalid"),
            "{bad:?}"
        );
    }
    assert_eq!(keep(&pool).await, "never");
}

/// Uncheck from the list: the task is open again and leaves the list; an ended
/// repeating task gets its rule back; at 500 open tasks it is `task_limit` and nothing
/// changes; an unknown handle is `task_gone`.
#[sqlx::test]
async fn unchecking_from_the_list(pool: PgPool) {
    let token = login(&pool).await;
    let router = super::app(&pool);
    let plain = put(&pool, "plain", Some("2 days")).await;
    let weekly = put(&pool, "weekly", Some("2 days")).await;
    sqlx::query(
        "INSERT INTO task_recurrence (task_id, kind, weekday, anchor, active)
         SELECT id, 'weekly', '1', '2026-11-16', false FROM tasks WHERE public_id = $1::uuid",
    )
    .bind(&weekly)
    .execute(&pool)
    .await
    .unwrap();
    for handle in [&plain, &weekly] {
        let r = send(
            &router,
            api(ReopenTask::PATH, format!("task={handle}"), &token),
        )
        .await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    }
    assert!(titles(&listed(&router, &token).await).is_empty());
    let state: Vec<(String, bool, Option<bool>)> = sqlx::query_as(
        "SELECT t.title, t.completed_at IS NULL, r.active FROM tasks t
           LEFT JOIN task_recurrence r ON r.task_id = t.id ORDER BY t.title",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        state,
        [
            ("plain".into(), true, None),
            ("weekly".into(), true, Some(true))
        ]
    );
    // The limit of 500 open tasks.
    let full = put(&pool, "full", Some("1 day")).await;
    sqlx::query(
        "INSERT INTO tasks (title, created_at)
         SELECT 'open ' || g, now() - interval '1 day' FROM generate_series(1, 498) AS g",
    )
    .execute(&pool)
    .await
    .unwrap();
    let before = world(&pool).await;
    let r = send(
        &router,
        api(ReopenTask::PATH, format!("task={full}"), &token),
    )
    .await;
    assert_eq!(
        (r.status, r.body.as_str()),
        (StatusCode::BAD_REQUEST, "ServerError|task_limit")
    );
    assert_eq!(world(&pool).await, before);
    assert_eq!(titles(&listed(&router, &token).await), ["full"]);
    for bad in [super::super::UNKNOWN, "x", ""] {
        let r = send(
            &router,
            api(ReopenTask::PATH, format!("task={bad}"), &token),
        )
        .await;
        assert_eq!(
            (r.status, r.body.as_str()),
            (StatusCode::NOT_FOUND, "ServerError|task_gone"),
            "{bad:?}"
        );
    }
    assert_eq!(world(&pool).await, before);
}

/// Delete from the list, then Undo: the task is gone from the list and comes back with
/// its day.
#[sqlx::test]
async fn deleting_with_undo_from_the_list(pool: PgPool) {
    let token = login(&pool).await;
    let router = super::app(&pool);
    let handle = put(&pool, "done", Some("3 days")).await;
    let day = listed(&router, &token).await["tasks"][0]["completed_on"].clone();
    let r = send(
        &router,
        api(DeleteTask::PATH, format!("task={handle}"), &token),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let undo: String = serde_json::from_str(&r.body).unwrap();
    assert!(titles(&listed(&router, &token).await).is_empty());
    let r = send(
        &router,
        api(UndoDeleteTask::PATH, format!("token={undo}"), &token),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let list = listed(&router, &token).await;
    assert_eq!(titles(&list), ["done"]);
    assert_eq!(list["tasks"][0]["id"], handle.as_str());
    assert_eq!(list["tasks"][0]["completed_on"], day);
}

/// TK016-A2, A3: another site's, a `null` or no `Origin` is 403 for the setting and for
/// unchecking; without a valid session all three are 401 and give no title. Nothing is
/// written; a link (GET) changes nothing either.
#[sqlx::test]
async fn origin_and_session_are_needed(pool: PgPool) {
    let token = login(&pool).await;
    let router = super::app(&pool);
    let handle = put(&pool, "SECRET", Some("1 day")).await;
    let before = (world(&pool).await, keep(&pool).await);
    let writes = [
        (SetKeepCompleted::PATH, "keep=never".to_owned()),
        (ReopenTask::PATH, format!("task={handle}")),
    ];
    for origin in BAD_ORIGINS {
        for (path, body) in &writes {
            let call = api(path, body.clone(), &token).origin(origin);
            let r = send(&router, call).await;
            assert_eq!(
                (r.status, r.body.as_str()),
                (StatusCode::FORBIDDEN, "ServerError|origin"),
                "{path} {origin:?}"
            );
        }
    }
    for cookie in invalid_cookies(&pool).await {
        for (path, body) in writes
            .iter()
            .map(|(p, b)| (*p, b.as_str()))
            .chain([(ListCompleted::PATH, "")])
        {
            let mut call = Call::post(path, body).json();
            if let Some(c) = &cookie {
                call = call.cookie(c.clone());
            }
            let r = send(&router, call).await;
            assert_eq!(
                (r.status, r.body.as_str()),
                (StatusCode::UNAUTHORIZED, "ServerError|unauthenticated"),
                "{path} {cookie:?}"
            );
        }
    }
    for (path, body) in &writes {
        let r = send(
            &router,
            Call::get(&format!("{path}?{body}")).session(&token),
        )
        .await;
        assert!(!r.status.is_success(), "GET {path}: {}", r.status);
    }
    // Logged out: the settings page leads to the login, without the title.
    let r = send(&router, Call::get("/settings")).await;
    assert!(!r.status.is_success() && !r.body.contains("SECRET"));
    assert_eq!((world(&pool).await, keep(&pool).await), before);
}
