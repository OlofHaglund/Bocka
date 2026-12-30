//! HTTP tests for custom views (VL002): `create_view` through the real router, the
//! custom view page and its redirects and headers, and the rendering of the pane
//! and the create-view dialog. The session and Origin checks of `create_view` are
//! in `edit.rs`.

use crate::auth::tests::data::{
    UNKNOWN, add, create_view, date_in, day, insert_tag, look, seed_views,
};
use crate::storage::file::Storage;
use axum::http::{StatusCode, header};
use leptos::server_fn::ServerFn;

use super::{
    Call, api, enc, invalid_cookies, login,
    pages::{attr, markup, stable_markup, tag_with, tags},
    redirects_to, send, world,
};
use crate::tasks::{
    api::{CreateTask, ListTasks, SetTaskCompleted},
    custom_views::{MatchMode, ViewForm, WindowBasis},
    view_api::CreateView,
};

/// A read-only call (no `Origin` needed) asking for JSON.
fn read(path: &str, body: impl Into<String>, token: &str) -> Call<'static> {
    let mut call = Call::post(path, body).json().session(token);
    call.origin = None;
    call
}

/// The body of a `create_view` call with the given name, mode, tags, due range and
/// window; everything else empty.
fn body(
    name: &str,
    mode: &str,
    tags: &str,
    due_from: &str,
    due_to: &str,
    basis: &str,
    days: &str,
) -> String {
    format!(
        "name={}&match_mode={}&tags={}&start_from=&start_to=&due_from={}&due_to={}&window_basis={}&window_days={}",
        enc(name),
        enc(mode),
        enc(tags),
        enc(due_from),
        enc(due_to),
        enc(basis),
        enc(days)
    )
}

/// Creates a view directly (no HTTP) with a due-from condition and returns its handle.
async fn direct_view(storage: &Storage, name: &str, k: i64) -> String {
    let form = ViewForm {
        name,
        match_mode: "all",
        tags: "",
        start_from: "",
        start_to: "",
        due_from: "2026-01-01",
        due_to: "",
        window_basis: "",
        window_days: "",
    };
    create_view(storage, &form, 1_700_000_000 + k * 100).await
}

/// VL002: `create_view` returns `{ id, name }` as JSON, the view is stored with its
/// conditions, and the new view's page works.
#[tokio::test]
async fn create_view_returns_the_handle_and_name() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let tag = insert_tag(&storage, "Work").await;
    let router = super::app(&storage);
    let r = send(
        &router,
        api(
            CreateView::PATH,
            body(
                "  My view ",
                "any",
                &tag,
                "2026-11-01",
                "2026-11-30",
                "due",
                "14",
            ),
            &token,
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.headers[header::CONTENT_TYPE], "application/json");
    assert_eq!(r.headers[header::CACHE_CONTROL], "private, no-store");
    assert!(r.body.contains("\"name\":\"My view\""), "{}", r.body);
    assert!(!r.body.contains("user_id"));
    let views = look(&storage, |book| {
        let views = book.views.iter();
        views
            .map(|(id, view)| (id.to_owned(), view.clone()))
            .collect::<Vec<_>>()
    })
    .await;
    let [(handle, view)] = &views[..] else {
        panic!("one view");
    };
    assert_eq!(view.mode, MatchMode::Any);
    let due = (view.due.from, view.due.to);
    assert_eq!(due, (Some(day("2026-11-01")), Some(day("2026-11-30"))));
    assert_eq!(view.window, Some((WindowBasis::Due, 14)));
    assert_eq!(view.tags.len(), 1);
    assert!(r.body.contains(handle));
    let page = send(
        &router,
        Call::get(&format!("/?view=custom:{handle}")).session(&token),
    )
    .await;
    assert_eq!(page.status, StatusCode::OK);
    let html = markup(&page.body);
    let current = tag_with(&html, "aria-current=\"page\"").expect("current view marked");
    assert_eq!(
        attr(current, "href").unwrap(),
        format!("/?view=custom:{handle}")
    );
}

/// VL002-A4, A9: hostile and invalid values are 400 with their code (404 for a tag
/// handle) and write nothing; the name is never echoed in an error.
#[tokio::test]
async fn invalid_views_are_rejected_with_codes_and_write_nothing() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let own = insert_tag(&storage, "Own").await;
    let before = world(&storage).await;
    let router = super::app(&storage);
    let long = "n".repeat(51);
    let eleven: String = (1..=11)
        .map(|i| format!("00000000-0000-4000-8000-{i:012x}"))
        .collect::<Vec<_>>()
        .join(" ");
    let cases: Vec<(String, StatusCode, &str)> = vec![
        (
            body("v", "all", "", "", "", "", ""),
            StatusCode::BAD_REQUEST,
            "view_empty",
        ),
        (
            body("", "all", &own, "", "", "", ""),
            StatusCode::BAD_REQUEST,
            "view_name_empty",
        ),
        (
            body(&long, "all", &own, "", "", "", ""),
            StatusCode::BAD_REQUEST,
            "view_name_long",
        ),
        (
            body("a\nb", "all", &own, "", "", "", ""),
            StatusCode::BAD_REQUEST,
            "view_name_chars",
        ),
        (
            body("a\u{202E}b", "all", &own, "", "", "", ""),
            StatusCode::BAD_REQUEST,
            "view_name_chars",
        ),
        (
            body("v", "all OR 1=1", &own, "", "", "", ""),
            StatusCode::BAD_REQUEST,
            "view_mode",
        ),
        (
            body("v", "ALL", &own, "", "", "", ""),
            StatusCode::BAD_REQUEST,
            "view_mode",
        ),
        (
            body("v", "", &own, "", "", "", ""),
            StatusCode::BAD_REQUEST,
            "view_mode",
        ),
        (
            body("v", "all", "", "", "", "due; DROP TABLE tasks", "7"),
            StatusCode::BAD_REQUEST,
            "view_window",
        ),
        (
            body("v", "all", "", "", "", "due", "1; select pg_sleep(60)"),
            StatusCode::BAD_REQUEST,
            "view_window",
        ),
        (
            body("v", "all", "", "", "", "due", "0"),
            StatusCode::BAD_REQUEST,
            "view_window",
        ),
        (
            body("v", "all", "", "", "", "due", "366"),
            StatusCode::BAD_REQUEST,
            "view_window",
        ),
        (
            body("v", "all", "", "", "", "due", "99999999999"),
            StatusCode::BAD_REQUEST,
            "view_window",
        ),
        (
            body("v", "all", "", "", "", "due", ""),
            StatusCode::BAD_REQUEST,
            "view_window",
        ),
        (
            body("v", "all", &own, "", "", "", "7"),
            StatusCode::BAD_REQUEST,
            "view_window",
        ),
        (
            body("v", "all", "", "2026-01-01'; --", "", "", ""),
            StatusCode::BAD_REQUEST,
            "date_invalid",
        ),
        (
            body("v", "all", "", "2026-02-30", "", "", ""),
            StatusCode::BAD_REQUEST,
            "date_invalid",
        ),
        (
            body("v", "all", "", "1999-12-31", "", "", ""),
            StatusCode::BAD_REQUEST,
            "date_range",
        ),
        (
            body("v", "all", "", "", "2101-01-01", "", ""),
            StatusCode::BAD_REQUEST,
            "date_range",
        ),
        (
            body("v", "all", "", "2026-11-09", "2026-11-08", "", ""),
            StatusCode::BAD_REQUEST,
            "date_order",
        ),
        (
            body("v", "all", &eleven, "", "", "", ""),
            StatusCode::BAD_REQUEST,
            "view_tags",
        ),
        (
            body("v", "all", &format!("{own} {UNKNOWN}"), "", "", "", ""),
            StatusCode::NOT_FOUND,
            "tag_gone",
        ),
        (
            body("v", "all", UNKNOWN, "", "", "", ""),
            StatusCode::NOT_FOUND,
            "tag_gone",
        ),
        (
            body("v", "all", "1", "", "", "", ""),
            StatusCode::NOT_FOUND,
            "tag_gone",
        ),
        (
            body("v", "all", "'; DROP TABLE tags;--", "", "", "", ""),
            StatusCode::NOT_FOUND,
            "tag_gone",
        ),
    ];
    for (b, status, code) in cases {
        let r = send(&router, api(CreateView::PATH, b, &token)).await;
        assert_eq!(r.status, status, "{code}: {}", r.body);
        assert_eq!(r.body, format!("ServerError|{code}"));
    }
    assert_eq!(world(&storage).await, before);
    // A taken name is 400 `view_name_taken`, in any case, and writes nothing more.
    let r = send(
        &router,
        api(
            CreateView::PATH,
            body("Work", "all", &own, "", "", "", ""),
            &token,
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let after = world(&storage).await;
    for name in ["Work", "work", "WORK"] {
        let r = send(
            &router,
            api(
                CreateView::PATH,
                body(name, "all", &own, "", "", "", ""),
                &token,
            ),
        )
        .await;
        assert_eq!(
            (r.status, r.body.as_str()),
            (StatusCode::BAD_REQUEST, "ServerError|view_name_taken"),
            "{name}"
        );
    }
    assert_eq!(world(&storage).await, after);
}

/// VL002: 21st view is 400 `view_limit`, the 6th within a minute 400 `view_rate`.
#[tokio::test]
async fn limits_over_http() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let router = super::app(&storage);
    for i in 0..5 {
        let r = send(
            &router,
            api(
                CreateView::PATH,
                body(&format!("v{i}"), "all", "", "2026-01-01", "", "", ""),
                &token,
            ),
        )
        .await;
        assert_eq!(r.status, StatusCode::OK, "{i}: {}", r.body);
    }
    let r = send(
        &router,
        api(
            CreateView::PATH,
            body("v5", "all", "", "2026-01-01", "", "", ""),
            &token,
        ),
    )
    .await;
    assert_eq!(
        (r.status, r.body.as_str()),
        (StatusCode::BAD_REQUEST, "ServerError|view_rate")
    );
    seed_views(&storage, 20).await;
    let r = send(
        &router,
        api(
            CreateView::PATH,
            body("21st", "all", "", "2026-01-01", "", "", ""),
            &token,
        ),
    )
    .await;
    assert_eq!(
        (r.status, r.body.as_str()),
        (StatusCode::BAD_REQUEST, "ServerError|view_limit")
    );
}

/// VL002 (rendering): the pane lists the three defaults and then the custom views
/// (oldest first), each as `<a href="/?view=custom:<uuid>">` with the name as a
/// text node, and `aria-current="page"` on the current one; the "Create new View"
/// button is an enabled button in no form; nothing is pinned, so there is no Pinned Views.
#[tokio::test]
async fn pane_lists_custom_views_after_the_defaults() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let first = direct_view(&storage, "First view", 1).await;
    let second = direct_view(&storage, "Second view", 2).await;
    let router = super::app(&storage);
    for (path, current) in [
        ("/".to_owned(), "/?view=today".to_owned()),
        ("/?view=all".to_owned(), "/?view=all".to_owned()),
        (
            format!("/?view=custom:{first}"),
            format!("/?view=custom:{first}"),
        ),
        (
            format!("/?view=custom:{second}"),
            format!("/?view=custom:{second}"),
        ),
    ] {
        let page = send(&router, Call::get(&path).session(&token)).await;
        assert_eq!(page.status, StatusCode::OK, "{path}");
        let html = markup(&page.body);
        let nav = html
            .split("<nav")
            .nth(1)
            .unwrap()
            .split("</nav>")
            .next()
            .unwrap();
        // `<!>` is Leptos' placeholder for the dates that only an event has.
        let nav = &nav.replace("<!>", "");
        let (pinned, rest) = nav.split_once("<h2>Views</h2>").unwrap();
        assert!(!pinned.contains("<li") && !nav.contains("Pinned Views"));
        let views = rest.split_once("<h2>Tags</h2>").unwrap().0;
        let order: Vec<usize> = [
            "Today</a>",
            "Tomorrow</a>",
            "All</a>",
            ">First view</span></a>",
            ">Second view</span></a>",
        ]
        .iter()
        .map(|s| views.find(s).unwrap_or_else(|| panic!("{path}: {s}")))
        .collect();
        assert!(order.windows(2).all(|w| w[0] < w[1]), "{path}: {order:?}");
        assert_eq!(views.matches("<li").count(), 5);
        for (h, name) in [(&first, "First view"), (&second, "Second view")] {
            let link = tag_with(views, &format!("href=\"/?view=custom:{h}\"")).expect(name);
            assert!(link.starts_with("a "), "{link}");
        }
        assert_eq!(nav.matches("aria-current").count(), 1, "{path}");
        let marked = tag_with(nav, "aria-current=\"page\"").unwrap();
        assert_eq!(attr(marked, "href"), Some(current.as_str()), "{path}");
        let button = tag_with(nav, "button").unwrap();
        assert!(
            button.contains("type=\"button\"") && !button.contains("disabled"),
            "{button}"
        );
        assert!(
            nav.contains("Create new View") && !nav.contains("<form") && !nav.contains("<input")
        );
        // The nav has no form (above) and is not inside one.
        let before_nav = &html[..html.find("<nav").unwrap()];
        assert_eq!(
            before_nav.matches("<form").count(),
            before_nav.matches("</form>").count()
        );
    }
}

/// VL002 (rendering): the create-view dialog is in the page with a form that has a
/// Create button, a name, tag select, two date fields per range, window basis and
/// days, and Match all/any. (Creating a view with a name and a tag in the browser is
/// covered by `scripts/browser-test.py`; the dates, window and Match any are not.)
#[tokio::test]
async fn create_view_dialog_has_its_controls() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let page = send(&super::app(&storage), Call::get("/").session(&token)).await;
    let html = markup(&page.body);
    let start = html
        .find("<dialog aria-label=\"Custom view\"")
        .expect("dialog");
    let dialog = html[start..].split("</dialog>").next().unwrap();
    for needle in [
        "name=\"view_name\"",
        "name=\"view_start_from\"",
        "name=\"view_start_to\"",
        "name=\"view_due_from\"",
        "name=\"view_due_to\"",
        "name=\"window_basis\"",
        "name=\"window_days\"",
        "name=\"match_mode\" value=\"all\"",
        "name=\"match_mode\" value=\"any\"",
        "Match all",
        "Match any",
        "aria-label=\"Add tag\"",
        "<button type=\"submit\">Create</button>",
        "aria-label=\"Close\"",
        "<h2>Create new View</h2>",
    ] {
        assert!(dialog.contains(needle), "{needle}");
    }
    // The dialog has no field for a free-text condition or for a tag by name that
    // would be sent as a condition: only the controls above.
    assert!(!dialog.contains("name=\"tag_name\""));
}

/// VL002-A5, A6: hostile view names are escaped text in the pane of every page: in no
/// attribute, `href`, `id`, URL or the page title.
#[tokio::test]
async fn hostile_view_names_are_escaped_text_only() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let names = [
        "<script>alert(1)</script>",
        "\" onmouseover=x x=\"",
        "javascript:alert(1)",
        "../../login",
        "<img src=x onerror=alert(1)>",
    ];
    let mut handles = Vec::new();
    for (i, name) in names.iter().enumerate() {
        handles.push(direct_view(&storage, name, i as i64).await);
    }
    let router = super::app(&storage);
    let mut paths = vec!["/".to_owned(), "/?view=all".to_owned()];
    paths.extend(handles.iter().map(|h| format!("/?view=custom:{h}")));
    for path in paths {
        let page = send(&router, Call::get(&path).session(&token)).await;
        assert_eq!(page.status, StatusCode::OK, "{path}");
        let html = markup(&page.body);
        assert!(!html.contains("<script>alert"), "{path}");
        assert!(!html.contains("<img src=x"), "{path}");
        assert!(
            html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"),
            "{path}"
        );
        assert!(html.contains("<title>Bocka</title>"), "{path}");
        for t in tags(&html) {
            for needle in ["onmouseover", "onerror", "alert(1)", "javascript:"] {
                assert!(!t.contains(needle), "{path}: {t}");
            }
            if let Some(href) = attr(t, "href").filter(|h| h.starts_with("/?")) {
                let v = &href["/?view=".len()..];
                let ok = ["today", "tomorrow", "all"].contains(&v)
                    || v.strip_prefix("custom:")
                        .is_some_and(|h| crate::tasks::validation::parse_handle(h).is_some())
                    || v.strip_prefix("tag:").is_some();
                assert!(ok, "{path}: {href}");
            }
            for name in ["id", "title", "aria-label", "value"] {
                if let Some(v) = attr(t, name) {
                    assert!(!names.iter().any(|n| v.contains(n)), "{path}: {name}={v}");
                }
            }
        }
    }
    // The error banner never carries a name.
    let page = send(
        &router,
        Call::get("/?view=all&error=view_name_taken").session(&token),
    )
    .await;
    assert!(
        page.body
            .contains("You already have a view or event with that name.")
    );
}

/// VL002-A1, A3: the custom view page: `private, no-store`, `Referrer-Policy:
/// same-origin`, the view's tasks; logged out it redirects to `/login` and
/// `list_tasks` is 401 with no rows (no cookie, garbage, replayed, expired).
#[tokio::test]
async fn custom_view_page_headers_and_no_session() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    add(&storage, "OLD-DUE-ROW", Some("2026-01-02"), None).await;
    add(&storage, "NO-DATE-ROW", None, None).await;
    let h = direct_view(&storage, "Dated", 1).await;
    let router = super::app(&storage);
    let path = format!("/?view=custom:{h}");
    let page = send(&router, Call::get(&path).session(&token)).await;
    assert_eq!(page.headers[header::CACHE_CONTROL], "private, no-store");
    assert_eq!(page.headers[header::REFERRER_POLICY], "same-origin");
    assert!(page.body.contains("OLD-DUE-ROW") && !page.body.contains("NO-DATE-ROW"));
    let list = send(
        &router,
        read(ListTasks::PATH, format!("view=custom:{h}"), &token),
    )
    .await;
    assert!(
        list.body.contains("OLD-DUE-ROW") && list.body.contains("\"name\":\"Dated\""),
        "{}",
        list.body
    );
    assert!(list.body.contains(&format!("\"view\":\"custom:{h}\"")));
    for cookie in invalid_cookies(&storage).await {
        let mut call = Call::get(&path);
        if let Some(c) = &cookie {
            call = call.cookie(c.clone());
        }
        let r = send(&router, call).await;
        assert!(
            redirects_to(&r, "/login"),
            "{cookie:?}: {:?} {}",
            r.status,
            r.location()
        );
        let mut call = Call::post(ListTasks::PATH, format!("view=custom:{h}")).json();
        call.origin = None;
        if let Some(c) = &cookie {
            call = call.cookie(c.clone());
        }
        let r = send(&router, call).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{cookie:?}");
        assert!(
            !r.body.contains("OLD-DUE-ROW") && !r.body.contains("Dated"),
            "{cookie:?}"
        );
    }
}

/// VL002 unknown handle: `/?view=custom:<valid UUID that no view has>` renders the
/// same page as `zzz` (Today); numbers, a cut handle, other spellings, SQL text, a
/// long value and an extra `user_id` argument behave the same with no 500, and
/// `list_tasks` answers byte-identically.
#[tokio::test]
async fn unknown_custom_view_is_indistinguishable_from_zzz() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    add(&storage, "OLD-ROW", Some("2026-01-02"), None).await;
    let view = direct_view(&storage, "SECRET-VIEW-NAME", 1).await;
    let cut = &view[1..];
    let today = date_in("UTC", 0);
    add(&storage, "TODAY-ROW", Some(&today), None).await;
    let router = super::app(&storage);
    let get = |query: String| {
        let router = router.clone();
        let token = token.clone();
        async move { send(&router, Call::get(&format!("/?{query}")).session(&token)).await }
    };
    let zzz = get("view=zzz".into()).await;
    let reference = stable_markup(&zzz.body);
    assert!(reference.contains("TODAY-ROW"));
    let huge = format!("view=custom:{}", "a".repeat(6000));
    for query in [
        format!("view=custom:{UNKNOWN}"),
        format!("view=custom:{UNKNOWN}&user_id=1"),
        "view=custom:1".to_owned(),
        format!("view=custom:{cut}"),
        format!("view=CUSTOM:{view}"),
        format!("view=custom:{{{view}}}"),
        "view=custom:%27%3B%20DROP%20TABLE%20views%3B--".to_owned(),
        huge,
    ] {
        let r = get(query.clone()).await;
        assert_eq!(r.status, StatusCode::OK, "{:?}", query.len());
        let body = stable_markup(&r.body);
        assert_eq!(body, reference, "{:?}", query.len());
    }
    let r = get(format!("view=custom:{UNKNOWN}&view=all")).await;
    assert!(
        !r.status.is_server_error(),
        "repeated view parameters: {}",
        r.status
    );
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
    for view in [
        format!("custom:{UNKNOWN}"),
        "custom:1".to_owned(),
        format!("custom:{UNKNOWN}&user_id=1"),
        format!("custom:{cut}"),
    ] {
        let r = ask(view.clone()).await;
        assert_eq!((r.status, &r.body), (want.status, &want.body), "{view}");
    }
}

/// VL002 unknown tag handle: `create_view` with a valid UUID that no tag has is 404
/// `tag_gone`, the same as for a malformed handle, and writes nothing.
#[tokio::test]
async fn create_view_with_an_unknown_tag_is_tag_gone() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    insert_tag(&storage, "RealTag").await;
    let before = world(&storage).await;
    let router = super::app(&storage);
    let unknown = send(
        &router,
        api(
            CreateView::PATH,
            body("v", "all", UNKNOWN, "", "", "", ""),
            &token,
        ),
    )
    .await;
    let malformed = send(
        &router,
        api(
            CreateView::PATH,
            body("v", "all", "x", "", "", "", ""),
            &token,
        ),
    )
    .await;
    assert_eq!(
        (unknown.status, unknown.body.as_str()),
        (StatusCode::NOT_FOUND, "ServerError|tag_gone")
    );
    assert_eq!(
        (unknown.status, &unknown.body),
        (malformed.status, &malformed.body)
    );
    assert_eq!(world(&storage).await, before);
}

/// VL002: redirects after a create or a check from a custom view go to
/// `/?view=custom:<canonical uuid>`; a hostile `view` field never reaches the
/// redirect.
#[tokio::test]
async fn redirects_from_a_custom_view_use_the_canonical_handle() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let task = add(&storage, "a task", None, None).await;
    let view = direct_view(&storage, "Mine", 1).await;
    let other = direct_view(&storage, "Other", 2).await;
    let router = super::app(&storage);
    let create = |v: &str, title: &str| {
        Call::post(
            CreateTask::PATH,
            format!("title={}&due_date=&start_date=&view={}", enc(title), enc(v)),
        )
        .session(&token)
    };
    let check = |v: &str| {
        Call::post(
            SetTaskCompleted::PATH,
            format!("task={task}&completed=true&view={}", enc(v)),
        )
        .session(&token)
    };
    let canonical = format!("/?view=custom:{view}");
    for raw in [
        format!("custom:{view}"),
        format!("custom:{}", view.to_uppercase()),
    ] {
        let r = send(&router, create(&raw, "from view")).await;
        assert!(redirects_to(&r, &canonical), "{}", r.location());
        let r = send(&router, check(&raw)).await;
        assert!(redirects_to(&r, &canonical), "{}", r.location());
        let r = send(&router, create(&raw, "")).await;
        assert!(
            redirects_to(&r, &format!("{canonical}&error=title_empty")),
            "{}",
            r.location()
        );
    }
    for raw in [
        "https://evil/".to_owned(),
        "//evil".to_owned(),
        "custom:<script>".to_owned(),
        "custom:'; DROP TABLE views;--".to_owned(),
        format!("CUSTOM:{view}"),
        format!("custom:{view}/../.."),
        format!("custom:{view}&user_id=1"),
        format!("custom:{{{view}}}"),
        "custom:1".to_owned(),
        format!("custom:{other}"),
    ] {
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
            let ok = loc == "/?view=today" || loc == format!("/?view=custom:{other}");
            assert!(ok, "{raw:?} -> {loc}");
        }
    }
}
