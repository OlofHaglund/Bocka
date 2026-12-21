//! HTTP tests for tags (TA001) and tag views (TA002): `search_tags`,
//! `add_task_tag`, `remove_task_tag`, `create_task` with tags, the tag view page,
//! its redirects and headers, and the rendering of tag names and links. The
//! session and Origin checks of the tag functions are in `edit.rs`.

use axum::http::{StatusCode, header};
use leptos::server_fn::ServerFn;
use sqlx::PgPool;

use super::{
    Call, api, enc, login,
    pages::{attr, markup, stable_markup, tag_with, tags},
    redirects_to, send, world,
};
use crate::tasks::{
    api::{CreateTask, ListTasks, SetTaskCompleted},
    tag_api::{AddTaskTag, RemoveTaskTag, SearchTags},
    tests::{UNKNOWN, add, complete_at, insert_tag, link, tag_handle},
};

/// A read-only call (no `Origin` needed) asking for JSON.
fn read(path: &str, body: impl Into<String>, token: &str) -> Call<'static> {
    let mut call = Call::post(path, body).json().session(token);
    call.origin = None;
    call
}

/// A task with the tags `names`, inserted directly; returns its handle.
async fn tagged(pool: &PgPool, title: &str, names: &[&str]) -> String {
    let (id, h) = add(pool, title, None, None).await;
    for name in names {
        let tag_id: i64 = match sqlx::query_scalar("SELECT id FROM tags WHERE name = $1")
            .bind(name)
            .fetch_optional(pool)
            .await
            .unwrap()
        {
            Some(id) => id,
            None => insert_tag(pool, name).await.0,
        };
        link(pool, id, tag_id).await;
    }
    h
}

/// TA001-A8, A10: `search_tags` returns the matching tags as a JSON list of handle
/// and name, ignores an extra `user_id`, treats wildcards as plain text, never
/// echoes the prefix, and is `private, no-store`.
#[sqlx::test]
async fn search_tags_over_http(pool: PgPool) {
    let token = login(&pool).await;
    for name in ["Work", "work2", "home"] {
        insert_tag(&pool, name).await;
    }
    let router = super::app(&pool);
    let r = send(&router, read(SearchTags::PATH, "prefix=wo", &token)).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.headers[header::CACHE_CONTROL], "private, no-store");
    assert_eq!(r.headers[header::CONTENT_TYPE], "application/json");
    assert!(
        r.body.starts_with('[')
            && r.body.contains("\"name\":\"Work\"")
            && r.body.contains("\"name\":\"work2\""),
        "{}",
        r.body
    );
    assert!(!r.body.contains("home") && !r.body.contains("user_id"));
    // An extra user_id changes nothing.
    for extra in ["&user_id=2", "&user_id=1"] {
        let r = send(
            &router,
            read(SearchTags::PATH, format!("prefix=wo{extra}"), &token),
        )
        .await;
        assert!(!r.body.contains("home"), "{}", r.body);
        assert!(r.body.contains("\"name\":\"Work\""), "{}", r.body);
    }
    // Wildcards, SQL text and odd prefixes are plain text: empty lists, no 500, no echo.
    let long = "a".repeat(5000);
    for prefix in [
        "%",
        "_",
        "\\",
        "'; DROP TABLE tags;--",
        "javascript:alert(1)",
        "<script>",
        "a\nb",
        long.as_str(),
        "w%",
        "%%",
    ] {
        let r = send(
            &router,
            read(SearchTags::PATH, format!("prefix={}", enc(prefix)), &token),
        )
        .await;
        assert_eq!(r.status, StatusCode::OK, "{:?}", prefix.len());
        assert_eq!(r.body, "[]", "{:?}", prefix.len());
    }
    // An empty prefix returns the first tags, at most 8.
    let r = send(&router, read(SearchTags::PATH, "prefix=", &token)).await;
    assert_eq!(r.body.matches("\"name\"").count(), 3);
    let tag_rows: i64 = sqlx::query_scalar("SELECT count(*) FROM tags")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(tag_rows, 3);
}

/// TA001: `add_task_tag` and `remove_task_tag` return the task's tags as JSON; adding
/// twice and removing an absent tag are no-ops; the errors are 400 `tag_name`,
/// `tag_long` and `tag_count`; unknown and malformed tag handles are 404 `tag_gone`
/// with the same answer.
#[sqlx::test]
async fn add_and_remove_tag_over_http(pool: PgPool) {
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
    let r = send(&router, add_tag("Work")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert!(
        r.body.starts_with('[') && r.body.contains("\"name\":\"Work\""),
        "{}",
        r.body
    );
    let twice = send(&router, add_tag("WORK")).await;
    assert_eq!(twice.status, StatusCode::OK);
    assert_eq!(twice.body, r.body);
    let work = tag_handle(&pool, "Work").await;
    // Removing a tag the task does not have, with a tag that exists for the user.
    let (_, other) = add(&pool, "other task", None, None).await;
    let r = send(
        &router,
        api(AddTaskTag::PATH, format!("task={other}&name=Extra"), &token),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    let extra = tag_handle(&pool, "Extra").await;
    let r = send(
        &router,
        api(RemoveTaskTag::PATH, format!("task={h}&tag={extra}"), &token),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert!(r.body.contains("\"name\":\"Work\""), "{}", r.body);
    let r = send(
        &router,
        api(RemoveTaskTag::PATH, format!("task={h}&tag={work}"), &token),
    )
    .await;
    assert_eq!((r.status, r.body.as_str()), (StatusCode::OK, "[]"));
    // Errors.
    for (name, code) in [
        ("", "tag_name"),
        ("a b", "tag_name"),
        ("<script>", "tag_name"),
        (&"z".repeat(31), "tag_long"),
    ] {
        let r = send(&router, add_tag(name)).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{name:?}");
        assert_eq!(r.body, format!("ServerError|{code}"), "{name:?}");
    }
    for i in 0..10 {
        let r = send(&router, add_tag(&format!("t{i}"))).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    }
    let r = send(&router, add_tag("t10")).await;
    assert_eq!(
        (r.status, r.body.as_str()),
        (StatusCode::BAD_REQUEST, "ServerError|tag_count")
    );
    // An unknown or malformed tag handle is the same 404.
    let before = world(&pool).await;
    for raw in [UNKNOWN, "1", "x", ""] {
        let r = send(
            &router,
            api(
                RemoveTaskTag::PATH,
                format!("task={h}&tag={}", enc(raw)),
                &token,
            ),
        )
        .await;
        assert_eq!(
            (r.status, r.body.as_str()),
            (StatusCode::NOT_FOUND, "ServerError|tag_gone"),
            "{raw:?}"
        );
    }
    assert_eq!(world(&pool).await, before);
}

/// TA001-A2, TA002-A2: tag names never reach a URL, a redirect or an error: a
/// create with `#word` redirects to the plain view, a failing one carries only its
/// code, and every tag link is `/?view=tag:<uuid>`.
#[sqlx::test]
async fn tag_names_are_never_in_urls_redirects_or_errors(pool: PgPool) {
    let token = login(&pool).await;
    let router = super::app(&pool);
    let create = |title: &str, due: &str, view: &str| {
        Call::post(
            CreateTask::PATH,
            format!(
                "title={}&due_date={}&start_date=&view={}",
                enc(title),
                enc(due),
                enc(view)
            ),
        )
        .session(&token)
    };
    let r = send(&router, create("buy milk #evilname #Other", "", "all")).await;
    assert!(redirects_to(&r, "/?view=all"), "{}", r.location());
    let r = send(&router, create("x #evilname2", "2026-02-30", "all")).await;
    assert!(
        redirects_to(&r, "/?view=all&error=date_invalid"),
        "{}",
        r.location()
    );
    let r = send(
        &router,
        create(&format!("x #{}", "n".repeat(31)), "", "all"),
    )
    .await;
    assert!(
        redirects_to(&r, "/?view=all&error=tag_long"),
        "{}",
        r.location()
    );
    let r = send(&router, create("#only #tags", "", "all")).await;
    assert!(
        redirects_to(&r, "/?view=all&error=title_empty"),
        "{}",
        r.location()
    );
    let r = send(
        &router,
        create("x #a1 #a2 #a3 #a4 #a5 #a6 #a7 #a8 #a9 #a10 #a11", "", "all"),
    )
    .await;
    assert!(
        redirects_to(&r, "/?view=all&error=tag_count"),
        "{}",
        r.location()
    );
    let tags_made: Vec<String> = sqlx::query_scalar("SELECT name FROM tags ORDER BY name")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(tags_made, ["Other", "evilname"]);
    // Every link and form action of the page is built from handles, not names.
    let page = send(&router, Call::get("/?view=all").session(&token)).await;
    let html = markup(&page.body);
    assert!(html.contains(">evilname</a>") && html.contains(">Other</a>"));
    for t in tags(&html) {
        for name in ["href", "action", "src", "id", "title", "aria-label"] {
            if let Some(v) = attr(t, name) {
                assert!(
                    !v.contains("evilname") && !v.contains("Other"),
                    "{name}={v}"
                );
                if name == "href" && v.contains("tag") {
                    let handle = v.strip_prefix("/?view=tag:").expect(v);
                    assert!(
                        crate::tasks::validation::parse_handle(handle).is_some(),
                        "{v}"
                    );
                }
            }
        }
    }
}

/// TA001 unknown tag handle: an unknown or malformed tag handle in `create_task`'s
/// `tags` field redirects with `tag_gone` and creates no task.
#[sqlx::test]
async fn unknown_tag_handles_in_create_are_tag_gone(pool: PgPool) {
    let token = login(&pool).await;
    let (_, own) = insert_tag(&pool, "ATag").await;
    let router = super::app(&pool);
    let before = world(&pool).await;
    for tags_field in [
        UNKNOWN.to_owned(),
        "1".to_owned(),
        format!("{own} {UNKNOWN}"),
        "x".to_owned(),
    ] {
        let r = send(
            &router,
            Call::post(
                CreateTask::PATH,
                format!(
                    "title=x&due_date=&start_date=&tags={}&view=all",
                    enc(&tags_field)
                ),
            )
            .session(&token),
        )
        .await;
        assert!(
            redirects_to(&r, "/?view=all&error=tag_gone"),
            "{:?}: {}",
            tags_field.len(),
            r.location()
        );
    }
    assert_eq!(world(&pool).await, before);
    // The own tag works, and the view's prefilled tag attaches.
    let r = send(
        &router,
        Call::post(
            CreateTask::PATH,
            format!("title=x&due_date=&start_date=&tags={own}&view=all"),
        )
        .session(&token),
    )
    .await;
    assert!(redirects_to(&r, "/?view=all"), "{}", r.location());
    let list = send(
        &router,
        read(ListTasks::PATH, format!("view=tag:{own}"), &token),
    )
    .await;
    assert!(list.body.contains("\"title\":\"x\""), "{}", list.body);
}

/// TA002-A6: redirects after a create or a check from a tag view go to
/// `/?view=tag:<canonical uuid>`; hostile `view` values never reach the redirect:
/// they give `/?view=today` or the re-formatted handle.
#[sqlx::test]
async fn redirects_from_a_tag_view_use_the_canonical_handle(pool: PgPool) {
    let token = login(&pool).await;
    let h = tagged(&pool, "tagged task", &["Work"]).await;
    let tag = tag_handle(&pool, "Work").await;
    let (_, other) = insert_tag(&pool, "Other").await;
    let router = super::app(&pool);
    let create = |view: &str, title: &str| {
        Call::post(
            CreateTask::PATH,
            format!(
                "title={}&due_date=&start_date=&tags={tag}&view={}",
                enc(title),
                enc(view)
            ),
        )
        .session(&token)
    };
    let check = |view: &str| {
        Call::post(
            SetTaskCompleted::PATH,
            format!("task={h}&completed=true&view={}", enc(view)),
        )
        .session(&token)
    };
    let canonical = format!("/?view=tag:{tag}");
    for (raw, want) in [
        (format!("tag:{tag}"), canonical.clone()),
        (format!("tag:{}", tag.to_uppercase()), canonical.clone()),
    ] {
        let r = send(&router, create(&raw, "from tag view")).await;
        assert!(redirects_to(&r, &want), "{}", r.location());
        let r = send(&router, check(&raw)).await;
        assert!(redirects_to(&r, &want), "{}", r.location());
        let r = send(&router, create(&raw, "")).await;
        assert!(
            redirects_to(&r, &format!("{want}&error=title_empty")),
            "{}",
            r.location()
        );
    }
    let hostile = [
        "https://evil/".to_owned(),
        "//evil".to_owned(),
        "\\\\evil".to_owned(),
        "tag:<script>".to_owned(),
        "tag:'; DROP TABLE tags;--".to_owned(),
        format!("TAG:{tag}"),
        format!("tag:{tag}/../.."),
        format!("tag:{tag}&user_id=1"),
        format!("tag:{{{tag}}}"),
        format!("tag:{tag}\n/evil"),
        "tag:1".to_owned(),
        other.clone(),
        format!("tag:{other}"),
        format!("custom:{other}"),
    ];
    for raw in hostile {
        for r in [
            send(&router, create(&raw, "x")).await,
            send(&router, check(&raw)).await,
        ] {
            let loc = r.location().to_owned();
            assert!(r.status.is_redirection(), "{raw:?}");
            assert!(
                !loc.contains("evil") && !loc.contains("DROP") && !loc.contains("script"),
                "{raw:?} -> {loc}"
            );
            let ok = loc == "/?view=today"
                || loc == format!("/?view=tag:{other}")
                || loc == format!("/?view=custom:{other}");
            assert!(ok, "{raw:?} -> {loc}");
        }
    }
}

/// TA002 (page): `/?view=tag:<uuid>` shows the tag's tasks, marks the tag in the
/// pane, and the response is `private, no-store` with `Referrer-Policy:
/// same-origin`; logged out it redirects to `/login`.
#[sqlx::test]
async fn tag_view_page_headers_and_content(pool: PgPool) {
    let token = login(&pool).await;
    tagged(&pool, "TAGGED-ROW", &["Work"]).await;
    add(&pool, "UNTAGGED-ROW", None, None).await;
    let tag = tag_handle(&pool, "Work").await;
    let router = super::app(&pool);
    let path = format!("/?view=tag:{tag}");
    let page = send(&router, Call::get(&path).session(&token)).await;
    assert_eq!(page.status, StatusCode::OK);
    assert_eq!(page.headers[header::CACHE_CONTROL], "private, no-store");
    assert_eq!(page.headers[header::REFERRER_POLICY], "same-origin");
    assert!(page.body.contains("TAGGED-ROW") && !page.body.contains("UNTAGGED-ROW"));
    let html = markup(&page.body);
    let current = tag_with(&html, "aria-current=\"page\"").expect("current marker");
    assert_eq!(attr(current, "href"), Some(path.as_str()));
    let out = send(&router, Call::get(&path)).await;
    assert!(
        redirects_to(&out, "/login"),
        "{:?} {}",
        out.status,
        out.location()
    );
    // The same through the list function: no session is 401 with no rows.
    let mut call = Call::post(ListTasks::PATH, format!("view=tag:{tag}")).json();
    call.origin = None;
    let r = send(&router, call).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    assert!(!r.body.contains("TAGGED-ROW"));
}

/// TA002 unknown handle: `view=tag:<valid UUID that no tag has>` renders the same
/// page as `view=zzz` (Today); numbers, database ids, other spellings, padding,
/// SQL text, NUL, a long value and an extra `user_id` argument all give 200 and
/// Today, with no tag of the instance leaking into the rows; `list_tasks` gives
/// byte-identical answers.
#[sqlx::test]
async fn unknown_tag_view_is_indistinguishable_from_zzz(pool: PgPool) {
    let token = login(&pool).await;
    tagged(&pool, "TAGGED-ROW", &["SecretTag"]).await;
    let tag = tag_handle(&pool, "SecretTag").await;
    let tag_id: i64 = sqlx::query_scalar("SELECT id FROM tags")
        .fetch_one(&pool)
        .await
        .unwrap();
    let today = super::db_date(&pool, "UTC", 0).await;
    add(&pool, "TODAY-ROW", Some(&today), None).await;
    let router = super::app(&pool);
    let get = |query: String| {
        let router = router.clone();
        let token = token.clone();
        async move { send(&router, Call::get(&format!("/?{query}")).session(&token)).await }
    };
    let zzz = get("view=zzz".into()).await;
    assert_eq!(zzz.status, StatusCode::OK);
    let reference = stable_markup(&zzz.body);
    assert!(reference.contains("TODAY-ROW") && !reference.contains("TAGGED-ROW"));
    let huge = format!("view=tag:{}", "a".repeat(6000));
    for query in [
        format!("view=tag:{UNKNOWN}"),
        format!("view=tag:{UNKNOWN}&user_id=1"),
        "view=tag:1".to_owned(),
        format!("view=tag:{tag_id}"),
        format!("view=TAG:{tag}"),
        format!("view=tag:{{{tag}}}"),
        format!("view=tag:{tag}%20"),
        "view=tag:%27%3B%20DROP%20TABLE%20tags%3B--".to_owned(),
        "view=tag:%00".to_owned(),
        huge,
    ] {
        let r = get(query.clone()).await;
        assert_eq!(r.status, StatusCode::OK, "{:?}", query.len());
        let body = stable_markup(&r.body);
        assert!(!body.contains("TAGGED-ROW"), "{:?}", query.len());
        assert_eq!(body, reference, "{:?}", query.len());
        assert_eq!(r.headers[header::CACHE_CONTROL], "private, no-store");
    }
    // Repeated `view` parameters in the page URL (a GET page is not a server function).
    let r = get(format!("view=tag:{UNKNOWN}&view=all")).await;
    assert!(!r.status.is_server_error(), "{}", r.status);
    // The list function answers the same bytes for unknown handles and `zzz`.
    let ask = |view: String| {
        let router = router.clone();
        let token = token.clone();
        async move {
            send(
                &router,
                read(ListTasks::PATH, format!("view={}", enc(&view)), &token),
            )
            .await
        }
    };
    let want = ask("zzz".into()).await;
    assert_eq!(want.status, StatusCode::OK);
    for view in [
        format!("tag:{UNKNOWN}"),
        format!("tag:{UNKNOWN}&user_id=1"),
        "tag:1".to_owned(),
        format!("tag:{tag_id}"),
    ] {
        let r = ask(view.clone()).await;
        assert_eq!((r.status, &r.body), (want.status, &want.body), "{view}");
    }
    assert!(!want.body.contains("TAGGED-ROW"));
}

/// TA002: the pane's Tags list has one link per tag of the user (with or without an
/// active task), `href="/?view=tag:<uuid>"`, text the name without `#`, sorted ignoring case,
/// `aria-current="page"` on the current one; tag links in rows have the same form
/// and are not inside the title button.
#[sqlx::test]
async fn pane_and_row_tag_links(pool: PgPool) {
    let token = login(&pool).await;
    tagged(&pool, "ROW-ONE", &["banana", "Apple"]).await;
    let done = tagged(&pool, "ROW-DONE", &["Cherry"]).await;
    sqlx::query(
        "UPDATE tasks SET completed_at = now() - interval '5 days' WHERE public_id = $1::uuid",
    )
    .bind(&done)
    .execute(&pool)
    .await
    .unwrap();
    let router = super::app(&pool);
    let page = send(&router, Call::get("/?view=all").session(&token)).await;
    let html = markup(&page.body);
    let nav = html
        .split("<nav")
        .nth(1)
        .unwrap()
        .split("</nav>")
        .next()
        .unwrap();
    let tag_section = nav.split_once("<h2>Tags</h2>").unwrap().1;
    let links: Vec<String> = tags(tag_section)
        .into_iter()
        // The settings link in the pane footer is not a tag link.
        .filter(|t| t.starts_with("a href=\"/?view=tag:"))
        .map(str::to_owned)
        .collect();
    assert_eq!(links.len(), 3, "{links:?}");
    let texts: Vec<String> = super::sub_tags::links(tag_section)
        .into_iter()
        .map(|(_, text)| text)
        .collect();
    // Under "Tags" the outline of a tag is not needed.
    assert!(!tag_section.contains("task-tag"), "{tag_section}");
    assert_eq!(texts[..3], ["Apple", "banana", "Cherry"]);
    for (link, name) in links.iter().zip(["Apple", "banana", "Cherry"]) {
        let want = format!("/?view=tag:{}", tag_handle(&pool, name).await);
        assert_eq!(attr(link, "href"), Some(want.as_str()));
        assert!(!link.contains("aria-current"));
    }
    // Row links: same form, after the title button, never inside it.
    let row = html
        .split("<li data-menu")
        .find(|r| r.contains("ROW-ONE"))
        .expect("row");
    let button_end = row.find("</button>").unwrap();
    let first_tag_link = row.find("class=\"task-tag\"").unwrap();
    assert!(first_tag_link > button_end);
    let button = &row[row.find("<button").unwrap()..button_end];
    assert!(!button.contains("<a "), "{button}");
    let row_links: Vec<&str> = tags(row)
        .into_iter()
        .filter(|t| t.contains("class=\"task-tag\""))
        .collect();
    assert_eq!(row_links.len(), 2);
    let row_texts: Vec<String> = super::sub_tags::links(row)
        .into_iter()
        .map(|(_, text)| text)
        .collect();
    assert_eq!(row_texts[..2], ["Apple", "banana"]);
    for link in row_links {
        assert!(attr(link, "href").unwrap().starts_with("/?view=tag:"));
    }
    // The current tag is marked, only it.
    let apple = tag_handle(&pool, "Apple").await;
    let page = send(
        &router,
        Call::get(&format!("/?view=tag:{apple}")).session(&token),
    )
    .await;
    let html = markup(&page.body);
    assert_eq!(html.matches("aria-current=\"page\"").count(), 1);
    let cur = tag_with(&html, "aria-current=\"page\"").unwrap();
    assert_eq!(attr(cur, "href").unwrap(), format!("/?view=tag:{apple}"));
    // The chip of the create form.
    let chip = html.split("<li class=\"chip\">").nth(1).expect("the chip");
    let chip = chip.split("</span>").next().unwrap();
    assert!(chip.ends_with(">Apple"), "{chip}");
    // The tag with only an old completed task is in the pane and has a view.
    let cherry = tag_handle(&pool, "Cherry").await;
    let page = send(
        &router,
        Call::get(&format!("/?view=tag:{cherry}")).session(&token),
    )
    .await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        !page.body.contains("ROW-DONE"),
        "completed long ago: shown nowhere"
    );
    assert!(
        markup(&page.body).contains(&format!(
            "aria-current=\"page\" href=\"/?view=tag:{cherry}\""
        )) || markup(&page.body).contains(&format!(
            "href=\"/?view=tag:{cherry}\" aria-current=\"page\""
        ))
    );
    let _ = complete_at;
}

/// TA001-A1, TA002-A5: hostile tag names inserted directly in the table are escaped
/// text in the pane, the rows, the create form's chip in the tag view and the
/// completed area, and appear in no attribute, `href`, `id` or URL.
#[sqlx::test]
async fn hostile_tag_names_are_escaped_text_only(pool: PgPool) {
    let token = login(&pool).await;
    // TA003: a name with `/` needs a parent (tags_parent_check), so the script
    // tag is not closed here.
    let names = [
        "<script>alert(1)",
        "\" onmouseover=x x=\"",
        "javascript:alert(1)",
        "<img src=x onerror=alert(1)>",
    ];
    let mut handles = Vec::new();
    for (i, name) in names.iter().enumerate() {
        let h = tagged(&pool, &format!("row {i}"), &[name]).await;
        handles.push(h);
    }
    let done = tagged(&pool, "completed row", &[names[0], names[1]]).await;
    sqlx::query("UPDATE tasks SET completed_at = now() WHERE public_id = $1::uuid")
        .bind(&done)
        .execute(&pool)
        .await
        .unwrap();
    let router = super::app(&pool);
    let mut paths = vec!["/?view=all".to_owned(), "/".to_owned()];
    for name in names {
        paths.push(format!("/?view=tag:{}", tag_handle(&pool, name).await));
    }
    for path in paths {
        let page = send(&router, Call::get(&path).session(&token)).await;
        assert_eq!(page.status, StatusCode::OK, "{path}");
        let html = markup(&page.body);
        assert!(!html.contains("<script>alert"), "{path}");
        assert!(!html.contains("<img src=x"), "{path}");
        assert!(
            html.contains(">&lt;script&gt;alert(1)</") || path == "/",
            "{path}"
        );
        for t in tags(&html) {
            for needle in ["onmouseover", "onerror", "alert(1)", "javascript:"] {
                assert!(!t.contains(needle), "{path}: {t}");
            }
            if let Some(href) = attr(t, "href") {
                assert!(
                    !href.contains("alert") && !href.contains("script"),
                    "{path}: {href}"
                );
            }
        }
        // No tag name in any URL: every link is a fixed view or `tag:<uuid>`.
        for t in tags(&html) {
            if let Some(href) = attr(t, "href").filter(|h| h.starts_with("/?")) {
                let ok = href.starts_with("/?view=") && {
                    let v = &href["/?view=".len()..];
                    ["today", "tomorrow", "all"].contains(&v)
                        || v.strip_prefix("tag:")
                            .is_some_and(|h| crate::tasks::validation::parse_handle(h).is_some())
                };
                assert!(ok, "{path}: {href}");
            }
        }
    }
    let _ = (handles, complete_at);
}
