//! HTTP tests for sub tags (TA003): the "Sub tags" line and the "in parent" link
//! of a tag view in the server-rendered page, the pane with main tags only,
//! `list_tasks` with `sub_tags` and `parent_tag`, `add_task_tag`,
//! `search_tags` and `create_task` with `/` names, and hostile names in the new
//! links (text nodes only, `href` from the handle).

use axum::http::StatusCode;
use leptos::server_fn::ServerFn;
use sqlx::PgPool;

use super::{
    Call, api, enc, login,
    pages::{attr, markup, tags},
    redirects_to, send, world,
};
use crate::tasks::{
    api::{CreateTask, ListTasks},
    messages::task_error_message,
    tag_api::{AddTaskTag, SearchTags},
    tag_store::add_task_tag,
    tests::{add, insert_tag, link, tag_handle},
};

/// A read-only call (no `Origin` needed) asking for JSON.
fn read(path: &str, body: impl Into<String>, token: &str) -> Call<'static> {
    let mut call = Call::post(path, body).json().session(token);
    call.origin = None;
    call
}

/// A task with the tags `names` (sub tags allowed), added through the service.
pub(super) async fn tagged(pool: &PgPool, title: &str, names: &[&str]) -> String {
    let (_, h) = add(pool, title, None, None).await;
    for name in names {
        add_task_tag(pool, &h, name, None).await.unwrap();
    }
    h
}

/// The markup between the first `<div class="tag-family"` and its `</div>`, or
/// `None` when the page has no such block.
pub(super) fn family(html: &str) -> Option<&str> {
    let start = html.find("<div class=\"tag-family\"")?;
    let end = html[start..].find("</div>")? + start;
    Some(&html[start..end])
}

/// The markup of the pane (`<nav ... class="left-pane"` to its `</nav>`).
pub(super) fn pane(html: &str) -> &str {
    let start = html.find("class=\"left-pane\"").expect("pane");
    let end = html[start..].find("</nav>").expect("pane end") + start;
    &html[start..end]
}

/// The text of each `<a ...>text</a>` in `html` without the tags in it, with its
/// `href`.
pub(super) fn links(html: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = html;
    while let Some(start) = rest.find("<a ") {
        let open_end = rest[start..].find('>').unwrap() + start;
        let close = rest[open_end..].find("</a>").unwrap() + open_end;
        let open = &rest[start + 1..open_end];
        let inside = &rest[open_end..close];
        let text = inside
            .split('<')
            .map(|part| part.split_once('>').map_or(part, |(_, text)| text))
            .collect();
        out.push((attr(open, "href").unwrap_or("").to_owned(), text));
        rest = &rest[close..];
    }
    out
}

/// GET the view of the tag `handle` and return its markup.
async fn tag_page(router: &axum::Router, token: &str, handle: &str) -> String {
    let page = send(
        router,
        Call::get(&format!("/?view=tag:{handle}")).session(token),
    )
    .await;
    assert_eq!(page.status, StatusCode::OK);
    markup(&page.body)
}

/// TA003, TA003-A4: the view of `a` has a "Sub tags" line with a link to `a/b`
/// and `a/b/c` (text the full name without `#`, `href` from the handle) and no parent
/// link; the view of `a/b` links to `a` ("in a") and lists `a/b/c`; the view of
/// `a/b/c` has only the parent link; a tag without family and other views have
/// no block; the pane lists only `a`.
#[sqlx::test]
async fn sub_tags_line_and_parent_link(pool: PgPool) {
    let token = login(&pool).await;
    tagged(&pool, "ROW-SUB", &["a/b/c"]).await;
    tagged(&pool, "ROW-PLAIN", &["plain"]).await;
    let (a, ab, abc) = (
        tag_handle(&pool, "a").await,
        tag_handle(&pool, "a/b").await,
        tag_handle(&pool, "a/b/c").await,
    );
    let router = super::app(&pool);

    let html = tag_page(&router, &token, &a).await;
    let block = family(&html).expect("tag-family block");
    assert!(!block.contains("tag-parent"), "{block}");
    let nav = tag_with_class(block, "sub-tags").expect("sub-tags nav");
    assert!(nav.starts_with("nav "), "{nav}");
    assert_eq!(attr(nav, "aria-label"), Some("Sub tags"));
    assert!(block.contains(">Sub tags<"), "{block}");
    assert_eq!(
        links(block),
        [
            (format!("/?view=tag:{ab}"), "a/b".to_owned()),
            (format!("/?view=tag:{abc}"), "a/b/c".to_owned()),
        ]
    );
    // The row is in the main tag's view and shows the full name.
    assert!(html.contains("ROW-SUB"));
    let row = html.split("ROW-SUB").nth(1).unwrap();
    assert_eq!(
        links(row)[0],
        (format!("/?view=tag:{abc}"), "a/b/c".to_owned())
    );
    assert!(!html.contains("#a"), "a tag is shown with its #");
    assert!(!html.contains("ROW-PLAIN"));
    // The pane: main tags only.
    let pane_links: Vec<String> = links(pane(&html))
        .into_iter()
        .filter(|(href, _)| href.starts_with("/?view=tag:"))
        .map(|(_, text)| text)
        .collect();
    assert_eq!(pane_links, ["a", "plain"]);

    let html = tag_page(&router, &token, &ab).await;
    let block = family(&html).expect("tag-family block");
    let parent = tag_with_class(block, "tag-parent").expect("parent line");
    assert!(parent.starts_with("p "), "{parent}");
    assert!(block.contains("in "), "{block}");
    assert_eq!(
        links(block),
        [
            (format!("/?view=tag:{a}"), "a".to_owned()),
            (format!("/?view=tag:{abc}"), "a/b/c".to_owned()),
        ]
    );

    let html = tag_page(&router, &token, &abc).await;
    let block = family(&html).expect("tag-family block");
    assert!(tag_with_class(block, "sub-tags").is_none(), "{block}");
    assert_eq!(
        links(block),
        [(format!("/?view=tag:{ab}"), "a/b".to_owned())]
    );

    let plain = tag_handle(&pool, "plain").await;
    let html = tag_page(&router, &token, &plain).await;
    assert!(family(&html).is_none());
    for path in ["/?view=all", "/?view=today", "/"] {
        let page = send(&router, Call::get(path).session(&token)).await;
        assert!(family(&markup(&page.body)).is_none(), "{path}");
    }
}

/// The first tag of `html` whose `class` attribute has the class `class`.
fn tag_with_class<'a>(html: &'a str, class: &str) -> Option<&'a str> {
    tags(html)
        .into_iter()
        .find(|t| attr(t, "class").is_some_and(|c| c.split_whitespace().any(|x| x == class)))
}

/// TA003-A2, A4: hostile names in the parent and sub-tag links are escaped text
/// nodes; no attribute carries them; every `href` is `/?view=tag:<uuid>`.
#[sqlx::test]
async fn hostile_names_in_the_family_links_are_text_only(pool: PgPool) {
    let token = login(&pool).await;
    let parent_name = "<img src=x onerror=alert(1)>";
    let child_name = "<img src=x onerror=alert(1)>/<script>alert(2)</script>";
    let (parent, parent_h) = insert_tag(&pool, parent_name).await;
    let child: (i64, String) = sqlx::query_as(
        "INSERT INTO tags (name, name_key, parent_id) VALUES ($1, lower($1), $2)
         RETURNING id, public_id::text",
    )
    .bind(child_name)
    .bind(parent)
    .fetch_one(&pool)
    .await
    .unwrap();
    let (task, _) = add(&pool, "HOSTILE-ROW", None, None).await;
    link(&pool, task, child.0).await;
    let router = super::app(&pool);
    for (handle, own) in [(&parent_h, parent_name), (&child.1, child_name)] {
        let html = tag_page(&router, &token, handle).await;
        assert!(!html.contains("<script>alert(2)"), "{own}");
        assert!(!html.contains("<img src=x"), "{own}");
        let block = family(&html).expect("tag-family block");
        assert!(
            block.contains("&lt;script&gt;alert(2)&lt;/script&gt;")
                || block.contains(">&lt;img src=x onerror=alert(1)&gt;</a>"),
            "{block}"
        );
        for t in tags(block) {
            for needle in ["onerror", "alert(", "script"] {
                assert!(!t.contains(needle), "{own}: {t}");
            }
        }
        for (href, _) in links(block) {
            let h = href.strip_prefix("/?view=tag:").expect("tag link");
            assert!(
                crate::tasks::validation::parse_handle(h).is_some(),
                "{href}"
            );
        }
        assert!(html.contains("HOSTILE-ROW"), "the row is in both views");
    }
}

/// TA003: `list_tasks` returns `sub_tags` (handle and name, sorted) and
/// `parent_tag`; other views give an empty list and `null`; the pane's `tags`
/// are main tags only.
#[sqlx::test]
async fn list_tasks_returns_sub_tags_and_parent(pool: PgPool) {
    let token = login(&pool).await;
    tagged(&pool, "x", &["a/Zed", "a/beta"]).await;
    let (a, beta) = (
        tag_handle(&pool, "a").await,
        tag_handle(&pool, "a/beta").await,
    );
    let zed = tag_handle(&pool, "a/Zed").await;
    let router = super::app(&pool);
    let r = send(
        &router,
        read(ListTasks::PATH, format!("view=tag:{a}"), &token),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(
        v["sub_tags"],
        serde_json::json!([
            { "id": beta, "name": "a/beta" },
            { "id": zed, "name": "a/Zed" }
        ])
    );
    assert!(v["parent_tag"].is_null());
    assert_eq!(v["tags"], serde_json::json!([{ "id": a, "name": "a" }]));
    let r = send(
        &router,
        read(ListTasks::PATH, format!("view=tag:{zed}"), &token),
    )
    .await;
    let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(v["sub_tags"], serde_json::json!([]));
    assert_eq!(v["parent_tag"], serde_json::json!({ "id": a, "name": "a" }));
    let r = send(&router, read(ListTasks::PATH, "view=all", &token)).await;
    let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(v["sub_tags"], serde_json::json!([]));
    assert!(v["parent_tag"].is_null());
}

/// TA003: `add_task_tag` over HTTP creates the ancestors and returns only the
/// task's tag; `tag_depth`, `tag_long` and `tag_name` are 400 with their codes
/// and write nothing; `search_tags` with `a/` finds the sub tags.
#[sqlx::test]
async fn add_and_search_sub_tags_over_http(pool: PgPool) {
    let token = login(&pool).await;
    let (_, h) = add(&pool, "task", None, None).await;
    let router = super::app(&pool);
    let add_tag = |name: &str| {
        api(
            AddTaskTag::PATH,
            format!("task={h}&name={}", enc(name)),
            &token,
        )
    };
    let r = send(&router, add_tag("åka-iväg/hemkomst")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(v.as_array().unwrap().len(), 1);
    assert_eq!(v[0]["name"], "åka-iväg/hemkomst");
    let before = world(&pool).await;
    let s31 = format!("a/{}", "s".repeat(31));
    let n61 = format!("{}/{}", "a".repeat(30), "b".repeat(30));
    for (name, code) in [
        ("a/b/c/d", "tag_depth"),
        (s31.as_str(), "tag_long"),
        (n61.as_str(), "tag_long"),
        ("a//b", "tag_name"),
        ("/a", "tag_name"),
        ("a/", "tag_name"),
        ("a\u{2215}b", "tag_name"),
        ("a\u{FF0F}b", "tag_name"),
        ("a\\b", "tag_name"),
    ] {
        let r = send(&router, add_tag(name)).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{name:?}");
        assert_eq!(r.body, format!("ServerError|{code}"), "{name:?}");
    }
    assert_eq!(world(&pool).await, before);
    let r = send(
        &router,
        read(
            SearchTags::PATH,
            format!("prefix={}", enc("åka-iväg/")),
            &token,
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(v.as_array().unwrap().len(), 1, "{}", r.body);
    assert_eq!(v[0]["name"], "åka-iväg/hemkomst");
}

/// TA003: a create with `#a/b/c/d` redirects with `error=tag_depth` only (no
/// name in the URL) and writes nothing; the page shows the message; a create
/// with `#a/b` redirects to the plain view.
#[sqlx::test]
async fn create_with_a_deep_tag_is_tag_depth(pool: PgPool) {
    let token = login(&pool).await;
    let router = super::app(&pool);
    let create = |title: &str| {
        Call::post(
            CreateTask::PATH,
            format!("title={}&due_date=&start_date=&view=all", enc(title)),
        )
        .session(&token)
    };
    let before = world(&pool).await;
    let r = send(&router, create("x #secret/b/c/d")).await;
    assert!(
        redirects_to(&r, "/?view=all&error=tag_depth"),
        "{}",
        r.location()
    );
    assert_eq!(world(&pool).await, before);
    let page = send(
        &router,
        Call::get("/?view=all&error=tag_depth").session(&token),
    )
    .await;
    assert!(
        page.body.contains(task_error_message("tag_depth")),
        "message shown"
    );
    let r = send(&router, create("x #secret/b")).await;
    assert!(redirects_to(&r, "/?view=all"), "{}", r.location());
    let names: Vec<String> = sqlx::query_scalar("SELECT name FROM tags ORDER BY name_key")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(names, ["secret", "secret/b"]);
}
