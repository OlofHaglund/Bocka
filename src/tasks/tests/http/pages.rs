//! Rendering tests of the home page `/` (TK001 prefill, TK002 list, TK003 checkbox
//! rows and completed area, VL001 pane): the server-rendered HTML of the real
//! router. Leptos streams the lists in a `<template>` after `</html>`, which is
//! part of the body text these tests look at.

use crate::auth::tests::data::{
    UNKNOWN, add, add_many, complete_at, complete_days_ago, count, date_in, seed,
};
use crate::storage::file::Storage;
use axum::http::StatusCode;
use leptos::server_fn::ServerFn;

use super::{Call, Reply, enc, login, redirects_to, send};
use crate::tasks::{api::CreateTask, book::records::Task};

/// The page as the browser shows it: what was streamed is put [`in_place`], and the
/// `<script>...</script>` blocks are left out (the serialized resources are JSON, not
/// markup).
pub(super) fn markup(body: &str) -> String {
    let mut out = String::new();
    let mut rest = body;
    while let Some(start) = rest.find("<script") {
        out.push_str(&rest[..start]);
        match rest[start..].find("</script>") {
            Some(end) => rest = &rest[start + end + "</script>".len()..],
            None => {
                rest = "";
            }
        }
    }
    out.push_str(rest);
    in_place(out)
}

/// Puts streamed content in its place, as the script after it does in the browser.
///
/// When a list is not ready in time, Leptos sends the fallback between the markers
/// `<!--s-1-o-->` and `<!--s-1-c-->`, and the content later in `<template id="1-f">`.
/// When it is ready, the content is in place at once, without markers. Which of the two
/// happens depends on the speed of the computer, so no test may depend on it. The
/// content itself is not changed; a template without its markers fails the test.
fn in_place(mut html: String) -> String {
    const START: &str = "<template id=\"";
    const END: &str = "</template>";
    while let Some(start) = html.find(START) {
        let (id, rest) = html[start + START.len()..]
            .split_once("f\">")
            .expect("the id of a streamed part");
        let (content, _) = rest.split_once(END).expect("the end of a streamed part");
        let (open, close) = (format!("<!--s-{id}o-->"), format!("<!--s-{id}c-->"));
        let content = content.to_owned();
        let end = html.len() - rest.len() + content.len() + END.len();
        html.replace_range(start..end, "");
        let from = html.find(&open).unwrap_or_else(|| panic!("no {open}"));
        let to = html.find(&close).unwrap_or_else(|| panic!("no {close}"));
        html.replace_range(from..to + close.len(), &content);
    }
    html
}

/// The answer to `call` while every read of the storage takes a moment, so the parts of the
/// page that need one are streamed. The runtime must have one thread for blocking work,
/// which is kept busy here: one pause always waits behind the running one, so whatever the
/// page asks for next comes after a whole pause.
async fn send_streamed(router: &axum::Router, call: Call<'_>) -> Reply {
    let pause = || {
        let time = std::time::Duration::from_millis(100);
        tokio::task::spawn_blocking(move || std::thread::sleep(time))
    };
    let mut running = pause();
    let mut waiting = pause();
    let be_busy = async {
        loop {
            running.await.unwrap();
            running = std::mem::replace(&mut waiting, pause());
        }
    };
    tokio::select! {
        reply = send(router, call) => reply,
        () = be_busy => unreachable!(),
    }
}

/// [`markup`] gives the same for both forms of a page, also when a streamed part has
/// another one in it; a real difference in the streamed content is still found.
#[test]
fn both_forms_of_a_page_are_the_same() {
    let at_once = "<main><h1>Tasks</h1><ol><li>a</li><li><b>b</b></li></ol></main></html>";
    let streamed = |row: &str| {
        format!(
            "<main><h1>Tasks</h1><!--s-1-o--><p>Loading…</p><!--s-1-c--></main></html>\
             <template id=\"1-f\"><ol><li>a</li><!--s-1-2-o--><!>…<!--s-1-2-c--></ol></template>\
             <script nonce=\"x\">let id = \"1-\";</script>\
             <template id=\"1-2-f\"><li><b>{row}</b></li></template><script>2</script>"
        )
    };
    assert_eq!(markup(at_once), at_once);
    assert_eq!(markup(&streamed("b")), at_once);
    assert_eq!(stable_markup(&streamed("b")), at_once);
    for other in ["c", "", "b ", "b</b><b>"] {
        assert_ne!(stable_markup(&streamed(other)), at_once, "{other:?}");
    }
}

/// The same with the real pages: an unknown view answered slowly (streamed) is the same
/// as Today answered at once, and another task in it makes a difference.
#[test]
fn a_streamed_page_is_compared_like_one_in_place() {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(1)
        .build()
        .unwrap()
        .block_on(compare_streamed_pages());
}

/// [`a_streamed_page_is_compared_like_one_in_place`] on its runtime.
async fn compare_streamed_pages() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let today = date_in("UTC", 0);
    add(&storage, "TODAY-ROW", Some(&today), None).await;
    let router = super::app(&storage);
    for (path, same) in [
        ("/", "/?view=zzz"),
        ("/settings", "/settings"),
        ("/templates", "/templates"),
    ] {
        let get = |path| Call::get(path).session(&token);
        let reference = stable_markup(&send(&router, get(path)).await.body);
        let slow = send_streamed(&router, get(same)).await.body;
        assert!(slow.contains("<template id=\""), "{same} was not streamed");
        assert_eq!(stable_markup(&slow), reference, "{same}");
        assert!(!reference.contains("<!--s-"), "{path}");
        let other = slow.replace("TODAY-ROW", "OTHER-ROW");
        assert_eq!(stable_markup(&other) == reference, path != "/", "{path}");
    }
}

/// [`markup`] with the per-request values removed (the `crossorigin` and `nonce`
/// attributes carry a random nonce), so that two responses can be compared.
pub(super) fn stable_markup(body: &str) -> String {
    let mut out = markup(body);
    for attr_name in ["crossorigin=\"", "nonce=\""] {
        let mut result = String::new();
        let mut rest = out.as_str();
        while let Some(at) = rest.find(attr_name) {
            result.push_str(&rest[..at + attr_name.len()]);
            rest = &rest[at + attr_name.len()..];
            match rest.find('"') {
                Some(end) => rest = &rest[end..],
                None => break,
            }
        }
        result.push_str(rest);
        out = result;
    }
    out
}

/// Every tag (`<...>`) of the markup, without the angle brackets.
pub(super) fn tags(html: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = html;
    while let Some(start) = rest.find('<') {
        let Some(end) = rest[start..].find('>') else {
            break;
        };
        out.push(&rest[start + 1..start + end]);
        rest = &rest[start + end + 1..];
    }
    out
}

/// The first tag that contains `needle`.
pub(super) fn tag_with<'a>(html: &'a str, needle: &str) -> Option<&'a str> {
    tags(html).into_iter().find(|t| t.contains(needle))
}

/// The value of attribute `name` inside one tag, if present.
pub(super) fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let marker = format!(" {name}=\"");
    let start = tag.find(&marker)? + marker.len();
    let end = tag[start..].find('"')?;
    Some(&tag[start..start + end])
}

/// A logged-in page load: `GET path` after inserting `titles` directly.
async fn page_for(storage: &Storage, path: &str, titles: &[&str]) -> Reply {
    let token = login(storage).await;
    for t in titles {
        add(storage, t, None, None).await;
    }
    send(&super::app(storage), Call::get(path).session(&token)).await
}

/// TK002-A2, TK001-A1: hostile titles are rendered as escaped text and create no
/// element.
#[tokio::test]
async fn hostile_titles_are_escaped_in_the_html() {
    let storage = Storage::in_memory();
    let reply = page_for(
        &storage,
        "/?view=all",
        &[
            "<script>alert(1)</script>",
            "\"><img src=x onerror=1>",
            "javascript:alert(1)",
        ],
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK);
    let html = markup(&reply.body);
    assert!(
        html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"),
        "{html}"
    );
    assert!(html.contains("&lt;img src=x onerror=1&gt;"), "{html}");
    assert!(!reply.body.contains("<script>alert(1)"));
    assert!(!html.contains("<img src=x"));
    for t in tags(&html) {
        assert!(!t.contains("onerror"), "{t}");
        assert!(!t.contains("javascript:"), "{t}");
    }
    assert!(!html.contains("href=\"javascript:"));
}

/// TK002-A2, TK003-A7, TK004-A4: a hostile title is only the text node of the
/// title button; the checkbox is named through `aria-labelledby` pointing at that
/// button's id; the title is in no attribute (`aria-label`, `title`, `value`), the
/// title button is in no `<label>`, and no element or tag is created from it.
#[tokio::test]
async fn hostile_title_is_only_a_button_text_node() {
    let storage = Storage::in_memory();
    let hostile = "onfocus=alert(1) autofocus x=\" <b>bold</b>";
    let token = login(&storage).await;
    let handle = add(&storage, hostile, None, None).await;
    let reply = send(
        &super::app(&storage),
        Call::get("/?view=all").session(&token),
    )
    .await;
    let html = markup(&reply.body);
    for t in tags(&html) {
        assert!(!t.contains("onfocus"), "title leaked into a tag: {t}");
        assert!(!t.contains("autofocus x="), "title leaked into a tag: {t}");
    }
    assert!(!html.contains("<b>bold"));
    assert!(html.contains("&lt;b&gt;bold&lt;/b&gt;"));
    let id = format!("task-title-{handle}");
    let button = tag_with(&html, &format!("id=\"{id}\"")).expect("title button");
    assert!(button.starts_with("button "), "{button}");
    assert!(button.contains("type=\"button\""), "{button}");
    let after = html.split(&format!("id=\"{id}\"")).nth(1).unwrap();
    let text = after
        .split_once('>')
        .unwrap()
        .1
        .split("</button>")
        .next()
        .unwrap();
    assert!(text.contains("onfocus=alert(1)"), "{text}");
    assert!(
        !text.contains('<'),
        "title text must be a plain text node: {text}"
    );
    let checkbox = tag_with(&html, "type=\"checkbox\"").expect("checkbox");
    assert_eq!(attr(checkbox, "aria-labelledby"), Some(id.as_str()));
    assert!(attr(checkbox, "aria-label").is_none(), "{checkbox}");
    assert!(!html.contains("<label class=\"task-title\""));
}

/// TK002-A6, TK003-A1: the HTML contains no database id or user id; the only
/// identifiers are the UUID handles, each in exactly one hidden `task` field and
/// not in a URL, `href`, `aria-label` or text. A handle may also be in the title
/// button's `id` and the checkbox's `aria-labelledby` (conventions: handles are
/// server-generated).
#[tokio::test]
async fn html_has_only_handles_each_in_one_hidden_field() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let mut handles = Vec::new();
    for t in ["one", "two", "three"] {
        handles.push(add(&storage, t, None, None).await);
    }
    let done = add(&storage, "four", None, None).await;
    complete_at(&storage, &done, "now").await;
    handles.push(done);
    let reply = send(
        &super::app(&storage),
        Call::get("/?view=all").session(&token),
    )
    .await;
    assert!(!reply.body.contains("user_id"));
    let html = markup(&reply.body);
    for needle in ["data-id", "data-task", "/tasks/", "task_id"] {
        assert!(!html.contains(needle), "{needle}");
    }
    for h in &handles {
        // Hidden field, the title button's id and the checkbox's aria-labelledby.
        assert_eq!(html.matches(h.as_str()).count(), 3, "{h}");
        let tag = tag_with(&html, h).unwrap();
        assert!(
            tag.contains("type=\"hidden\"") && tag.contains("name=\"task\""),
            "{tag}"
        );
    }
    for t in tags(&html) {
        for name in ["href", "aria-label", "title", "action"] {
            if let Some(value) = attr(t, name) {
                for h in &handles {
                    assert!(!value.contains(h.as_str()), "{t}");
                }
            }
        }
    }
    // The serialized data carries each id once and only as a handle (UUID).
    let ids: Vec<&str> = reply.body.split("\\\"id\\\":").skip(1).collect();
    assert_eq!(ids.len(), handles.len());
    for rest in ids {
        let value = rest.trim_start_matches("\\\"");
        assert!(
            handles.iter().any(|h| value.starts_with(h.as_str())),
            "{rest:.50}"
        );
    }
}

/// TK002: the page lists exactly the tasks there are, each with its handle, and
/// never a title or handle of a task that does not exist.
#[tokio::test]
async fn page_lists_exactly_the_tasks_there_are() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let h1 = add(&storage, "ALPHA-one", None, None).await;
    let h2 = add(&storage, "BRAVO-two", None, None).await;
    let router = super::app(&storage);
    let reply = send(&router, Call::get("/?view=all").session(&token)).await;
    for (title, handle) in [("ALPHA-one", &h1), ("BRAVO-two", &h2)] {
        assert!(reply.body.contains(title));
        assert!(reply.body.contains(handle.as_str()));
    }
    assert!(!reply.body.contains("CHARLIE"));
    assert!(!reply.body.contains(UNKNOWN));
}

/// TK002 rendering: each row shows the due date as `YYYY-MM-DD` when set (and no
/// time) and a muted "starts YYYY-MM-DD" only when the start date is after today.
#[tokio::test]
async fn rows_show_due_and_future_start_dates() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let today = date_in("UTC", 0);
    add(&storage, "dated", Some("2031-02-01"), Some("2031-01-01")).await;
    add(&storage, "started", Some("2031-02-02"), Some(&today)).await;
    add(&storage, "plain", None, None).await;
    let reply = send(
        &super::app(&storage),
        Call::get("/?view=all").session(&token),
    )
    .await;
    let html = markup(&reply.body);
    assert!(
        html.contains("<span class=\"task-due\">2031-02-01</span>"),
        "{html}"
    );
    assert!(html.contains("<span class=\"task-due\">2031-02-02</span>"));
    assert_eq!(html.matches("class=\"task-due\"").count(), 2);
    assert!(html.contains("starts <!>2031-01-01") || html.contains("starts 2031-01-01"));
    assert_eq!(html.matches("starts ").count(), 1);
    assert!(!html.contains("T00:00") && !html.contains("00:00:00"));
}

/// TK002: `GET /` shows the pane, the form and the list (no log out button); a
/// 200-character title without spaces is in the page and the CSS wraps it.
#[tokio::test]
async fn home_shows_pane_form_list_with_wrapping_css() {
    let storage = Storage::in_memory();
    let long = "W".repeat(200);
    let token = login(&storage).await;
    let today = date_in("UTC", 0);
    add(&storage, &long, Some(&today), None).await;
    let reply = send(&super::app(&storage), Call::get("/").session(&token)).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert!(reply.body.contains("name=\"title\""));
    assert!(!reply.body.contains("Log out"));
    assert!(reply.body.contains("class=\"left-pane\""));
    assert!(reply.body.contains(&long));
    assert!(reply.body.contains("<ol class=\"task-list\""));
    let css = include_str!("../../../../style/main.css");
    let rule = css
        .split("button.task-title {")
        .nth(1)
        .expect("button.task-title rule");
    assert!(
        rule.split('}')
            .next()
            .unwrap()
            .contains("overflow-wrap: anywhere")
    );
}

/// TK002 user story: an empty list shows "No tasks yet", not an error.
#[tokio::test]
async fn empty_list_shows_a_short_text() {
    let storage = Storage::in_memory();
    let reply = page_for(&storage, "/", &[]).await;
    assert!(reply.body.contains("No tasks yet"));
    // The create-view dialog has its own banner, but it is hidden and empty.
    let html = markup(&reply.body);
    for t in tags(&html) {
        if t.contains("error-banner") {
            assert!(t.contains(" hidden"), "visible error banner: {t}");
        }
    }
}

/// TK002: tasks are rendered newest first.
#[tokio::test]
async fn html_lists_newest_first() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    seed(&storage, 3, "item").await; // "item 1" is the newest
    let reply = send(
        &super::app(&storage),
        Call::get("/?view=all").session(&token),
    )
    .await;
    let pos = |s: &str| reply.body.find(s).unwrap_or_else(|| panic!("{s}"));
    assert!(pos("item 1") < pos("item 2") && pos("item 2") < pos("item 3"));
}

/// TK002: `/?error=title_empty` shows the message and still the list; an unknown
/// code shows the generic text and is not echoed; task codes have their own text.
#[tokio::test]
async fn error_banner_keeps_the_list_and_unknown_codes_are_generic() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    add(&storage, "still here", None, None).await;
    let router = super::app(&storage);
    let reply = send(
        &router,
        Call::get("/?view=all&error=title_empty").session(&token),
    )
    .await;
    assert!(
        reply.body.contains("Enter a title for the task."),
        "{}",
        reply.body
    );
    assert!(reply.body.contains("still here"));
    let reply = send(
        &router,
        Call::get("/?view=all&error=task_gone").session(&token),
    )
    .await;
    assert!(reply.body.contains("That task could not be found."));
    assert!(reply.body.contains("still here"));

    let generic = crate::auth::messages::error_message("server");
    let reply = send(
        &router,
        Call::get("/?view=all&error=%3Cb%3Ehax%3C%2Fb%3E").session(&token),
    )
    .await;
    assert!(reply.body.contains(generic), "{}", reply.body);
    assert!(!reply.body.contains("hax"));
    assert!(reply.body.contains("still here"));
}

/// TK002-A4: with 500 tasks of 200 characters the page renders within a generous
/// time and lists exactly 500 items.
#[tokio::test]
async fn full_page_renders_500_items() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let make = |i| Task {
        title: format!("{}{i:010}", "x".repeat(190)),
        ..Task::default()
    };
    add_many(&storage, 500, make).await;
    let started = std::time::Instant::now();
    let reply = send(
        &super::app(&storage),
        Call::get("/?view=all").session(&token),
    )
    .await;
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
    assert_eq!(
        reply
            .body
            .matches("<button type=\"button\" id=\"task-title-")
            .count(),
        500
    );
}

// ---------------------------------------------------------------- the pane

/// VL001: the pane links Today, Tomorrow and All to `/?view=...`; the current view
/// (Today for `/`) has `aria-current="page"` and the others do not.
#[tokio::test]
async fn pane_marks_the_current_view() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let router = super::app(&storage);
    let cases = [
        ("/", "today"),
        ("/?view=today", "today"),
        ("/?view=tomorrow", "tomorrow"),
        ("/?view=all", "all"),
        ("/?view=zzz", "today"),
        ("/?view[]=x", "today"),
        ("/?view=ALL", "today"),
    ];
    for (path, current) in cases {
        let reply = send(&router, Call::get(path).session(&token)).await;
        let html = markup(&reply.body);
        let nav = html
            .split("<nav")
            .nth(1)
            .unwrap()
            .split("</nav>")
            .next()
            .unwrap();
        for (view, label) in [("today", "Today"), ("tomorrow", "Tomorrow"), ("all", "All")] {
            let href = format!("href=\"/?view={view}\"");
            let link = tag_with(nav, &href).unwrap_or_else(|| panic!("{path}: no link {view}"));
            assert_eq!(
                link.contains("aria-current=\"page\""),
                view == current,
                "{path} {view}"
            );
            assert!(nav.contains(&format!(">{label}</a>")));
        }
        assert_eq!(nav.matches("aria-current").count(), 1, "{path}");
    }
    let home = markup(&send(&router, Call::get("/").session(&token)).await.body);
    let order: Vec<usize> = ["Today</a>", "Tomorrow</a>", "All</a>"]
        .iter()
        .map(|s| home.find(s).unwrap())
        .collect();
    assert!(order[0] < order[1] && order[1] < order[2]);
}

/// VL001-A4, VL002 (rendering): the pane has the headings Views and Tags, and no
/// Pinned Views while nothing is pinned (VL004); Views has the three defaults; Tags is
/// empty for a user with no tags; "Create new View" is an enabled button outside
/// any `<form>`, with no `formaction`.
#[tokio::test]
async fn pane_has_no_pinned_views_and_an_active_create_view_button() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let reply = send(&super::app(&storage), Call::get("/").session(&token)).await;
    let html = markup(&reply.body);
    let nav = html
        .split("<nav")
        .nth(1)
        .unwrap()
        .split("</nav>")
        .next()
        .unwrap();
    let (pinned, rest) = nav.split_once("<h2>Views</h2>").expect("headings");
    assert!(!nav.contains("Pinned Views"));
    let (views, tags) = rest.split_once("<h2>Tags</h2>").expect("Tags heading");
    assert!(!pinned.contains("<li"), "{pinned}");
    assert_eq!(views.matches("<li>").count(), 3);
    let tag_list = tags.split("<button").next().unwrap();
    assert!(!tag_list.contains("<li"), "{tag_list}");
    assert!(!nav.contains("<form") && !nav.contains("<input"));
    let button = tag_with(nav, "button").unwrap();
    assert!(
        !button.contains("disabled") && button.contains("type=\"button\""),
        "{button}"
    );
    assert!(!button.contains("formaction"));
    assert!(nav.contains("Create new View"));
    // The button is not inside a form anywhere in the page.
    let before = &html[..html.find("<nav").unwrap()];
    assert!(before.matches("<form").count() == before.matches("</form>").count());
}

/// VL001-A2: `?view=<script>alert(1)</script>` is not reflected and shows Today;
/// neither are other hostile values.
#[tokio::test]
async fn hostile_view_is_not_reflected() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let today = date_in("UTC", 0);
    add(&storage, "due today", Some(&today), None).await;
    add(&storage, "no date", None, None).await;
    let router = super::app(&storage);
    for (query, marker) in [
        ("view=%3Cscript%3Ealert(1)%3C%2Fscript%3E", "<script>alert"),
        ("view=zzz", "zzz"),
        ("view[]=zzz", "zzz"),
        ("view=%27%3B%20DROP%20TABLE%20tasks%3B--", "DROP TABLE"),
        ("view=%00", "%00"),
        ("view=https%3A%2F%2Fevil.example%2F", "evil.example"),
        ("view=all&view=zzz", "zzz"),
    ] {
        let reply = send(&router, Call::get(&format!("/?{query}")).session(&token)).await;
        assert_eq!(reply.status, StatusCode::OK, "{query}");
        assert!(!reply.body.contains(marker), "{query}");
        if query != "view=all&view=zzz" {
            assert!(reply.body.contains("due today"), "{query}");
            assert!(!reply.body.contains("no date"), "{query}");
        }
    }
    let long = "a".repeat(8000);
    let reply = send(
        &router,
        Call::get(&format!("/?view={long}")).session(&token),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK);
    assert!(!reply.body.contains(&long));
}

// ------------------------------------------------- the completed-today area

/// TK003 (rendering): the completed area is below the active list, has its task
/// with a checked checkbox, active rows are not checked, and the hidden
/// `completed` field is the opposite of the row's state.
#[tokio::test]
async fn completed_area_is_below_the_active_list_with_checked_boxes() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    add(&storage, "ACTIVE-ROW", None, None).await;
    let id = add(&storage, "DONE-ROW", None, None).await;
    complete_at(&storage, id, "now").await;
    let reply = send(
        &super::app(&storage),
        Call::get("/?view=all").session(&token),
    )
    .await;
    let html = markup(&reply.body);
    let active_at = html.find("ACTIVE-ROW").unwrap();
    let area_at = html.find("class=\"completed-area\"").unwrap();
    let done_at = html.find("DONE-ROW").unwrap();
    assert!(active_at < area_at && area_at < done_at);
    let (active_part, done_part) = html.split_at(area_at);
    assert!(!active_part.contains("type=\"checkbox\" checked"));
    assert!(done_part.contains("<input type=\"checkbox\" checked aria-labelledby=\"task-title-"));
    assert!(active_part.contains("name=\"completed\" value=\"true\""));
    assert!(done_part.contains("name=\"completed\" value=\"false\""));
}

/// TK003 / views.md: the completed area is absent when empty, and tasks completed
/// yesterday do not show.
#[tokio::test]
async fn completed_area_is_absent_when_empty() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    add(&storage, "ACTIVE-ROW", None, None).await;
    let id = add(&storage, "OLD-DONE", None, None).await;
    let router = super::app(&storage);
    complete_days_ago(&storage, id, 2).await;
    let reply = send(&router, Call::get("/?view=all").session(&token)).await;
    assert!(!reply.body.contains("completed-area"));
    assert!(!reply.body.contains("OLD-DONE"));
    assert!(reply.body.contains("ACTIVE-ROW"));
}

// ----------------------------------------------------------- create form

/// Reads the prefilled value of the due date field of the create form.
fn due_prefill(reply: &Reply) -> Option<String> {
    let html = markup(&reply.body);
    let tag = tag_with(&html, "name=\"due_date\"").expect("due date field");
    attr(tag, "value")
        .map(str::to_string)
        .filter(|v| !v.is_empty())
}

/// views.md, TK001: the due date is prefilled with today in Today, tomorrow in
/// Tomorrow and nothing in All (user's zone; UTC without a cookie), also with a
/// `tz` cookie; the start date is never prefilled.
#[tokio::test]
async fn create_form_prefills_the_due_date_per_view() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let router = super::app(&storage);
    for zone in ["UTC", "Pacific/Kiritimati", "Etc/GMT+12"] {
        for (path, offset) in [
            ("/", Some(0)),
            ("/?view=today", Some(0)),
            ("/?view=tomorrow", Some(1)),
            ("/?view=all", None),
        ] {
            let before = (date_in(zone, 0), date_in(zone, 1));
            let call = Call::get(path).session(&token);
            let call = if zone == "UTC" { call } else { call.tz(zone) };
            let reply = send(&router, call).await;
            let after = (date_in(zone, 0), date_in(zone, 1));
            let got = due_prefill(&reply);
            match offset {
                None => assert_eq!(got, None, "{zone} {path}"),
                Some(0) => assert!(
                    got == Some(before.0.clone()) || got == Some(after.0.clone()),
                    "{zone} {path}: {got:?}"
                ),
                Some(_) => assert!(
                    got == Some(before.1.clone()) || got == Some(after.1.clone()),
                    "{zone} {path}: {got:?}"
                ),
            }
            let html = markup(&reply.body);
            let start = tag_with(&html, "name=\"start_date\"").unwrap();
            assert!(attr(start, "value").unwrap_or("").is_empty());
        }
    }
}

/// views.md: the view is carried in a hidden `view` field of the create form, and
/// posting the prefilled value is accepted by the normal rules.
#[tokio::test]
async fn posting_the_prefilled_date_is_accepted() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let router = super::app(&storage);
    for (path, view) in [("/?view=today", "today"), ("/?view=tomorrow", "tomorrow")] {
        let page = send(&router, Call::get(path).session(&token)).await;
        let html = markup(&page.body);
        let hidden = tag_with(&html, "name=\"view\"").unwrap();
        assert_eq!(attr(hidden, "value"), Some(view));
        let due = due_prefill(&page).expect("prefill");
        let body = format!("title=t&due_date={}&start_date=&view={}", enc(&due), view);
        let reply = send(&router, Call::post(CreateTask::PATH, body).session(&token)).await;
        assert!(
            redirects_to(&reply, &format!("/?view={view}")),
            "{}",
            reply.location()
        );
    }
    assert_eq!(count(&storage).await, 2);
    // A task created from the Today form is shown in Today (due today).
    let page = send(&router, Call::get("/?view=today").session(&token)).await;
    assert!(page.body.contains(">t<") || page.body.contains(">t</span>"));
}

// ------------------------------------------------------------ date display

/// design/task-model.md "Showing dates": a row due in the current year shows
/// `MM-DD` without the year, a row due in another year keeps the full date.
#[tokio::test]
async fn rows_hide_the_year_only_in_the_current_year() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let year: i32 = date_in("UTC", 0)[..4].parse().unwrap();
    let (last, next) = (year - 1, year + 1);
    add(&storage, "this year", Some(&format!("{year}-03-05")), None).await;
    add(&storage, "last year", Some(&format!("{last}-04-06")), None).await;
    add(&storage, "next year", Some(&format!("{next}-05-07")), None).await;
    let reply = send(
        &super::app(&storage),
        Call::get("/?view=all").session(&token),
    )
    .await;
    let html = markup(&reply.body);
    // A date before today is overdue (design/views.md) and gets the extra class
    // and hidden text; the shown date is the same.
    let due = |text: &str| {
        html.contains(&format!("<span class=\"task-due\">{text}</span>"))
            || html.contains(&format!("<span class=\"task-due overdue\">{text}<"))
    };
    assert!(due("03-05"), "{html}");
    assert!(!html.contains(&format!("{year}-03-05<")), "{html}");
    assert!(due(&format!("{last}-04-06")), "{html}");
    assert!(due(&format!("{next}-05-07")), "{html}");
}

/// A future start date of the current year is also shown without the year.
#[tokio::test]
async fn future_start_date_in_the_current_year_hides_the_year() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let today = date_in("UTC", 0);
    let year = &today[..4];
    // Far enough ahead to be after today whatever the date is.
    let start = format!("{year}-12-31");
    if start > today {
        add(
            &storage,
            "later",
            Some(&format!("{year}-12-31")),
            Some(&start),
        )
        .await;
        let reply = send(
            &super::app(&storage),
            Call::get("/?view=all").session(&token),
        )
        .await;
        let html = markup(&reply.body);
        assert!(!html.contains(&format!("starts <!>{start}")), "{html}");
        assert!(!html.contains(&format!("starts {start}")), "{html}");
        assert!(html.contains("12-31"), "{html}");
    }
}

/// The hidden fields hold the full `YYYY-MM-DD` (never the short form) in the
/// Today view, the date button shows the short form, and no native date input
/// is left on the page.
#[tokio::test]
async fn hidden_due_date_is_full_and_no_native_date_input() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let router = super::app(&storage);
    let before = date_in("UTC", 0);
    let reply = send(&router, Call::get("/?view=today").session(&token)).await;
    let after = date_in("UTC", 0);
    let html = markup(&reply.body);
    let due = tag_with(&html, "name=\"due_date\"").expect("due date field");
    assert_eq!(attr(due, "type"), Some("hidden"), "{due}");
    let value = attr(due, "value").unwrap_or("");
    assert!(
        value == before || value == after,
        "{value} vs {before}/{after}"
    );
    assert_eq!(value.len(), 10);
    let start = tag_with(&html, "name=\"start_date\"").expect("start date field");
    assert_eq!(attr(start, "type"), Some("hidden"), "{start}");
    assert!(attr(start, "value").unwrap_or("").is_empty());
    assert!(!html.contains("type=\"date\""), "native date input present");
    assert!(!reply.body.contains("type=\"date\""));
    // The visible button shows the short form of the prefilled date.
    assert!(
        html.contains(&format!(">{}</button>", &value[5..])),
        "{html}"
    );
}

// ------------------------------------------------- no header, settings link

/// `/` has no header, no password link and no log out control.
#[tokio::test]
async fn home_has_no_header_password_link_or_logout() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let reply = send(&super::app(&storage), Call::get("/").session(&token)).await;
    assert_eq!(reply.status, StatusCode::OK);
    let html = markup(&reply.body);
    for text in [
        "<header",
        "Change password",
        "Log out",
        "href=\"/password\"",
    ] {
        assert!(!html.contains(text), "{text}");
    }
    assert!(!html.contains("logout"), "logout form or link");
}

/// APP001 to APP004 (replaces the placeholder): the settings icon is a
/// link to `/settings` with the accessible name "Settings", at the bottom of the
/// left pane after "Create new View", not in a form or another link, and not
/// marked as the current page on `/`.
#[tokio::test]
async fn settings_icon_is_a_link_in_the_left_pane() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let reply = send(&super::app(&storage), Call::get("/").session(&token)).await;
    let html = markup(&reply.body);
    assert_eq!(html.matches("class=\"settings-icon\"").count(), 1);
    let at = html.find("class=\"settings-icon\"").unwrap();
    let start = html[..at].rfind("<a ").unwrap();
    let link = &html[start..at + html[at..].find("</a>").unwrap()];
    let open = &link[..link.find('>').unwrap()];
    assert!(open.contains("href=\"/settings\""), "{open}");
    assert!(open.contains("aria-label=\"Settings\""), "{open}");
    assert!(!open.contains("aria-current"), "{open}");
    assert!(!open.contains(" disabled"), "{open}");
    assert!(link.contains("aria-hidden=\"true\""), "svg is decorative");
    // Inside nav.left-pane, in the footer, after the Create new View button.
    let nav = html.find("class=\"left-pane\"").expect("left pane");
    assert!(
        html[..nav]
            .rfind("<nav")
            .is_some_and(|n| !html[n..nav].contains('>'))
    );
    let nav_end = nav + html[nav..].find("</nav>").unwrap();
    let footer = html[nav..].find("class=\"pane-footer\"").expect("footer") + nav;
    let create = nav
        + html[nav..]
            .find("Create new View")
            .expect("create view button");
    assert!(
        nav < create && create < footer && footer < start && start < nav_end,
        "{nav} {create} {footer} {start} {nav_end}"
    );
    // Not inside a form or a link: every <form>/<a> before it is closed.
    let before = &html[..start];
    assert_eq!(
        before.matches("<form").count(),
        before.matches("</form>").count()
    );
    assert_eq!(
        before.matches("<a ").count(),
        before.matches("</a>").count()
    );
}

/// `/?notice=password_changed` shows "Password changed." in the right pane
/// (`section.task-page`) before the error banner; an unknown notice shows nothing
/// and is not echoed.
#[tokio::test]
async fn password_changed_notice_is_in_the_task_page() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let router = super::app(&storage);
    let reply = send(
        &router,
        Call::get("/?notice=password_changed").session(&token),
    )
    .await;
    let html = markup(&reply.body);
    let section = html
        .find("<section class=\"task-page\"")
        .expect("task page");
    let notice = html.find("Password changed.").expect("notice");
    assert!(section < notice);
    assert!(html[section..notice].matches("</section>").count() == 0);
    if let Some(err) = html[section..].find("class=\"error-banner\"") {
        assert!(notice < section + err);
    }
    let reply = send(&router, Call::get("/?notice=zz_unknown_zz").session(&token)).await;
    assert!(!reply.body.contains("notice-banner"));
    assert!(!reply.body.contains("Password changed."));
    assert!(!reply.body.contains("zz_unknown_zz"));
}

// ------------------------------------------------------------ the repeat section

/// TK001: the browser must not restore an old choice in the Repeat and reminder hour
/// lists after a reload, so both have `autocomplete="off"`.
#[tokio::test]
async fn repeat_and_reminder_lists_are_not_restored_by_the_browser() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let reply = send(&super::app(&storage), Call::get("/").session(&token)).await;
    let html = markup(&reply.body);
    // The opening tag of the list that holds the option `label`.
    let list_with = |label: &str| {
        let option = html.find(label).unwrap_or_else(|| panic!("no {label}"));
        let tag = &html[html[..option].rfind("<select").expect("list")..];
        tag[..tag.find('>').unwrap()].to_owned()
    };
    for label in ["Does not repeat", "No reminder"] {
        let tag = list_with(label);
        assert!(tag.contains("autocomplete=\"off\""), "{label}: {tag}");
    }
}

/// Recurrence UI regression: the Repeat section of the create form's due date is
/// in the server-rendered page without any calendar open (it used to live inside
/// the calendar, which closes when a day is picked). It is not inside a
/// `.calendar` element, the start date has none, and the detail dialog (built on
/// the client after `get_task_detail`) is not part of the server HTML.
#[tokio::test]
async fn create_form_always_shows_the_repeat_section_under_the_due_date() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let reply = send(&super::app(&storage), Call::get("/").session(&token)).await;
    assert_eq!(reply.status, StatusCode::OK);
    let html = markup(&reply.body);

    // No calendar is open, so the section cannot be inside one.
    assert!(!html.contains("class=\"calendar\""), "a calendar is open");
    assert_eq!(html.matches("class=\"repeat-section\"").count(), 1);

    let at = html.find("class=\"repeat-section\"").unwrap();
    let section = &html[at..];
    let section = &section[..section.find("repeat-hint").expect("hint")];
    // The label is the grid sibling just before the section, not inside it.
    assert!(!section.contains(">Repeat</label>"), "{section}");
    assert!(
        html[..at].trim_end().ends_with(">Repeat</label><div"),
        "label is not the sibling before the section"
    );
    assert!(section.contains("<select"), "{section}");
    for label in [
        "Does not repeat",
        "Weekly",
        "Monthly",
        "Yearly",
        "after completion",
    ] {
        assert!(section.contains(label), "missing {label}: {section}");
    }
    for name in [
        "recur",
        "recur_n",
        "recur_unit",
        "recur_weekday",
        "recur_month",
        "recur_day",
    ] {
        let tag = format!("name=\"{name}\" type=\"hidden\"");
        assert!(html.contains(&tag), "missing hidden input {name}");
    }

    // Directly after the due date field and before the start date field.
    let due = html.find("name=\"due_date\"").expect("due field");
    let start = html.find("name=\"start_date\"").expect("start field");
    assert!(due < at && at < start, "section is not under the due date");

    // The detail dialog's fields are not server-rendered (loaded on demand).
    assert!(!html.contains("detail_due"));

    // Grid layout: `.date-popover` is a two-column grid, so its direct children
    // must be label/control pairs (labels in the odd positions).
    let kids = top_level_children(&html, "id=\"date-popover\"");
    let shape: Vec<(String, bool, bool)> = kids
        .iter()
        .map(|(tag, open)| {
            (
                tag.clone(),
                open.contains("class=\"repeat-label\""),
                open.contains("class=\"date-field\"") || open.contains("class=\"repeat-section"),
            )
        })
        .collect();
    let tags: Vec<&str> = kids.iter().map(|(t, _)| t.as_str()).collect();
    assert_eq!(
        tags,
        [
            "label", "div", "label", "div", "label", "div", "label", "div"
        ],
        "{kids:?}"
    );
    assert_eq!(kids.len() % 2, 0);
    assert!(kids[1].1.contains("class=\"date-field\""), "{kids:?}");
    assert!(
        shape[2].1 && kids[2].1.contains("class=\"repeat-label\""),
        "{kids:?}"
    );
    assert!(kids[3].1.contains("class=\"repeat-section\""), "{kids:?}");
    assert!(
        html.contains(">Remind me</label>") && html.contains("name=\"remind_at\""),
        "remind field"
    );
    // The reminder pair sits after Repeat and before the start date.
    assert!(
        shape[4].1 && kids[4].1.contains("class=\"repeat-label\""),
        "{kids:?}"
    );
    assert!(
        kids[5]
            .1
            .contains("class=\"repeat-section remind-section\""),
        "{kids:?}"
    );
    assert!(kids[7].1.contains("class=\"date-field\""), "{kids:?}");
    assert!(shape[1].2 && shape[3].2 && shape[7].2);
}

/// The direct children (tag name and opening tag text) of the element whose
/// opening tag contains `marker`.
fn top_level_children(html: &str, marker: &str) -> Vec<(String, String)> {
    const VOID: [&str; 5] = ["input", "br", "img", "hr", "meta"];
    let at = html.find(marker).expect("element");
    let start = html[..at].rfind('<').unwrap();
    let mut rest = &html[start..];
    let mut depth = 0usize;
    let mut kids = Vec::new();
    while let Some(lt) = rest.find('<') {
        rest = &rest[lt..];
        if rest.starts_with("<!--") {
            rest = &rest[rest.find("-->").map_or(rest.len(), |i| i + 3)..];
            continue;
        }
        if rest.starts_with("<!>") {
            rest = &rest[3..];
            continue;
        }
        let end = rest.find('>').expect("tag end") + 1;
        let tag = &rest[..end];
        rest = &rest[end..];
        if let Some(closing) = tag.strip_prefix("</") {
            let _ = closing;
            depth -= 1;
            if depth == 0 {
                break;
            }
            continue;
        }
        let name: String = tag[1..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect();
        if depth == 1 {
            kids.push((name.clone(), tag.to_string()));
        }
        if !VOID.contains(&name.as_str()) && !tag.ends_with("/>") {
            depth += 1;
        }
    }
    kids
}
