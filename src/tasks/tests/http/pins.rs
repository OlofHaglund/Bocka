//! Pinning views, events and tags (VL004, `user-stories/VL004-Pin-View.md`,
//! `design/views.md` "Pinning"): `set_pinned` through the real router (session,
//! Origin, wrong values), the left pane and the "Sub tags" line, and what happens to
//! a pin when its view, event or tag is deleted. Backup is in `backup/tests/pins.rs`.

use crate::auth::tests::data::{
    UNKNOWN, add, change, delete_task, insert_tag, link, look, tag_handle, undo_delete_task,
};
use crate::storage::file::Storage;
use axum::http::StatusCode;
use leptos::server_fn::ServerFn;

use super::{
    BAD_ORIGINS, Call, api,
    delete::{direct_event, direct_view},
    enc, invalid_cookies, login,
    pages::{attr, markup, stable_markup, tag_with, tags},
    send,
    sub_tags::{family, links, pane, tagged},
    world,
};
use crate::clock;
use crate::tasks::{
    delete_api::{DeleteEvent, DeleteView},
    pin_api::SetPinned,
    views::View,
};

/// The body of `set_pinned`.
fn body(view: &str, pinned: bool) -> String {
    format!("view={}&pinned={pinned}", enc(view))
}

/// Pins or unpins `view` over HTTP; it must succeed.
async fn set(router: &axum::Router, token: &str, view: &str, pinned: bool) {
    let reply = send(router, api(SetPinned::PATH, body(view, pinned), token)).await;
    assert_eq!(reply.status, StatusCode::OK, "{view}: {}", reply.body);
}

/// The stored pins as `kind name`, in pin order.
async fn pins(storage: &Storage) -> Vec<String> {
    look(storage, |book| {
        let views = book
            .views
            .iter()
            .map(|(_, v)| ("view", &v.name, v.pinned_at));
        let events = book
            .events
            .iter()
            .map(|(_, e)| ("event", &e.name, e.pinned_at));
        let tags = book.tags.iter().map(|(_, t)| ("tag", &t.name, t.pinned_at));
        let all = views.chain(events).chain(tags);
        let mut pins: Vec<(i64, String)> = all
            .filter_map(|(kind, name, at)| Some((at?, format!("{kind} {name}"))))
            .collect();
        pins.sort();
        pins.into_iter().map(|(_, pin)| pin).collect()
    })
    .await
}

/// The page at `path`.
async fn get(router: &axum::Router, token: &str, path: &str) -> String {
    let reply = send(router, Call::get(path).session(token)).await;
    assert_eq!(reply.status, StatusCode::OK, "{path}");
    reply.body
}

/// The `href`s of the pane's links in Pinned Views (`None` without that heading) and
/// in the lists below it.
fn pane_links(html: &str) -> (Option<Vec<String>>, Vec<String>) {
    let hrefs = |part: &str| links(part).into_iter().map(|(href, _)| href).collect();
    let pane = pane(html);
    let (top, rest) = pane.split_once("<h2>Views</h2>").expect("Views heading");
    let pinned = top.split_once("<h2>Pinned Views</h2>");
    (pinned.map(|(_, list)| hrefs(list)), hrefs(rest))
}

/// VL004, `design/tags.md` "Showing tags": a view, an event, a main tag and a sub tag move to Pinned Views, first
/// pinned first, and leave their own list; every page with the pane shows them;
/// unpinning all gives the first page back, without the heading. Only the pinned tags,
/// shown without `#`, have the outline that tells them from a view.
#[tokio::test]
async fn pinned_entries_move_to_the_top_and_back() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    tagged(&storage, "row", &["work/client", "plain"]).await;
    let view = format!("custom:{}", direct_view(&storage, "My view", 1).await);
    let event = format!("event:{}", direct_event(&storage, "My event", 2).await);
    let plain = format!("tag:{}", tag_handle(&storage, "plain").await);
    let work = format!("tag:{}", tag_handle(&storage, "work").await);
    let client = format!("tag:{}", tag_handle(&storage, "work/client").await);
    let router = super::app(&storage);
    let before = get(&router, &token, "/?view=all").await;
    let (none, all) = pane_links(&markup(&before));
    assert_eq!(none, None, "no heading without pins");

    let order = [&client, &event, &plain, &view];
    for entry in order {
        set(&router, &token, entry, true).await;
    }
    let want: Vec<String> = order.iter().map(|v| format!("/?view={v}")).collect();
    let html = markup(&get(&router, &token, "/?view=all").await);
    let (pinned, rest) = pane_links(&html);
    assert_eq!(pinned.as_ref(), Some(&want));
    let left: Vec<String> = all
        .into_iter()
        .filter(|href| !want.contains(href))
        .collect();
    assert_eq!(
        rest, left,
        "the others stay in place, the pinned ones are gone"
    );
    assert!(rest.contains(&format!("/?view={work}")), "{rest:?}");
    // `<!>` is Leptos' placeholder for the dates that only an event has.
    let top = pane(&html).split("<h2>Views</h2>").next().unwrap();
    let top = top.replace("<!>", "");
    for text in [
        "<span class=\"task-tag\">work/client</span></a>",
        ">My event</span>",
        "pane-dates",
        "<span class=\"task-tag\">plain</span></a>",
        ">My view</span></a>",
    ] {
        assert!(top.contains(text), "{text} in {top}");
    }
    assert_eq!(pane(&html).matches("task-tag").count(), 2, "{top}");
    assert!(!top.contains('#'), "{top}");
    assert_eq!(
        top.matches("<li data-menu").count(),
        4,
        "each can be unpinned"
    );
    for path in ["/settings", "/templates"] {
        let html = markup(&get(&router, &token, path).await);
        assert!(html.contains("<h2>Pinned Views</h2>"), "{path}");
        let hrefs: Vec<String> = links(&html).into_iter().map(|(href, _)| href).collect();
        for href in &want {
            assert_eq!(
                hrefs.iter().filter(|h| *h == href).count(),
                1,
                "{path} {href}"
            );
        }
    }

    for entry in order {
        set(&router, &token, entry, false).await;
    }
    let after = get(&router, &token, "/?view=all").await;
    assert_eq!(stable_markup(&after), stable_markup(&before));
}

/// VL004: pinning again keeps the place, unpinning and pinning puts it last,
/// unpinning what is not pinned is no error, and the current view is marked once
/// when it is pinned.
#[tokio::test]
async fn pinning_twice_keeps_the_place() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let first = format!("custom:{}", direct_view(&storage, "First", 1).await);
    let second = format!("custom:{}", direct_view(&storage, "Second", 2).await);
    let router = super::app(&storage);
    set(&router, &token, &first, false).await;
    assert!(pins(&storage).await.is_empty());
    set(&router, &token, &first, true).await;
    set(&router, &token, &second, true).await;
    set(&router, &token, &first, true).await;
    assert_eq!(pins(&storage).await, ["view First", "view Second"]);

    let href = format!("/?view={first}");
    let html = markup(&get(&router, &token, &href).await);
    assert_eq!(pane(&html).matches("aria-current").count(), 1);
    let marked = tag_with(pane(&html), "aria-current=\"page\"").unwrap();
    assert_eq!(attr(marked, "href"), Some(href.as_str()));

    set(&router, &token, &first, false).await;
    set(&router, &token, &first, true).await;
    assert_eq!(pins(&storage).await, ["view Second", "view First"]);
}

/// VL004: the links of the "Sub tags" line have the context menu, also when the sub
/// tag is pinned; the line itself does not change.
#[tokio::test]
async fn the_sub_tags_line_has_the_menu() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    tagged(&storage, "row", &["work/client"]).await;
    let path = format!("/?view=tag:{}", tag_handle(&storage, "work").await);
    let client = format!("tag:{}", tag_handle(&storage, "work/client").await);
    let router = super::app(&storage);
    let html = markup(&get(&router, &token, &path).await);
    let line = family(&html).unwrap().to_owned();
    assert_eq!(line.matches("<li data-menu").count(), 1, "{line}");
    set(&router, &token, &client, true).await;
    let html = markup(&get(&router, &token, &path).await);
    assert_eq!(family(&html), Some(line.as_str()));
}

/// VL004-A3: default views, task handles, handles under the wrong prefix, unknown
/// handles and hostile values are 404 with a fixed code, and change nothing,
/// whether they pin or unpin.
#[tokio::test]
async fn wrong_views_are_refused_and_change_nothing() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let task = tagged(&storage, "row", &["sometag"]).await;
    let view = direct_view(&storage, "V", 1).await;
    let event = direct_event(&storage, "E", 2).await;
    let tag = tag_handle(&storage, "sometag").await;
    let router = super::app(&storage);
    // One pin, so that a wrong unpin would show.
    set(&router, &token, &format!("custom:{view}"), true).await;
    let before = (pins(&storage).await, world(&storage).await);
    let gone = "ServerError|view_gone";
    let tag_gone = "ServerError|tag_gone";
    let mut cases: Vec<(String, &str)> = [&task, &view, &event, UNKNOWN]
        .iter()
        .map(|h| (format!("tag:{h}"), tag_gone))
        .collect();
    for h in [&task, &event, &tag, UNKNOWN] {
        cases.push((format!("custom:{h}"), gone));
    }
    for h in [&task, &view, &tag, UNKNOWN] {
        cases.push((format!("event:{h}"), gone));
    }
    for raw in [
        "", "today", "tomorrow", "all", "custom:", "tag:%", "event:*", "task:1",
    ] {
        cases.push((raw.to_owned(), gone));
    }
    cases.extend([
        (view.clone(), gone),
        (format!("task:{task}"), gone),
        (format!("custom:{view}\0"), gone),
        (format!("custom:{view}' OR '1'='1"), gone),
        ("tag:' OR 1=1 --".to_owned(), gone),
        (format!("custom:{}", "A".repeat(10_000)), gone),
    ]);
    for (value, code) in cases {
        for pinned in [true, false] {
            let reply = send(&router, api(SetPinned::PATH, body(&value, pinned), &token)).await;
            assert_eq!(
                (reply.status, reply.body.as_str()),
                (StatusCode::NOT_FOUND, code),
                "{value:.60} {pinned}"
            );
        }
    }
    assert_eq!((pins(&storage).await, world(&storage).await), before);
}

/// VL004-A1: a foreign, `null` or missing `Origin` is 403, no valid session is 401,
/// a GET is no call at all; nothing is pinned or unpinned.
#[tokio::test]
async fn without_origin_or_session_nothing_is_pinned() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let pinned = format!("custom:{}", direct_view(&storage, "Pinned", 1).await);
    let other = format!("custom:{}", direct_view(&storage, "Other", 2).await);
    let router = super::app(&storage);
    set(&router, &token, &pinned, true).await;
    let calls = [body(&other, true), body(&pinned, false)];
    for call in &calls {
        for origin in BAD_ORIGINS {
            let request = api(SetPinned::PATH, call.clone(), &token).origin(origin);
            let reply = send(&router, request).await;
            assert_eq!(reply.status, StatusCode::FORBIDDEN, "{origin:?}");
            assert_eq!(reply.body, "ServerError|origin", "{origin:?}");
        }
        for cookie in invalid_cookies(&storage).await {
            let mut request = Call::post(SetPinned::PATH, call.clone()).json();
            if let Some(c) = &cookie {
                request = request.cookie(c.clone());
            }
            let reply = send(&router, request).await;
            assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{cookie:?}");
            assert_eq!(reply.body, "ServerError|unauthenticated");
        }
        let path = format!("{}?{call}", SetPinned::PATH);
        let reply = send(&router, Call::get(&path).session(&token)).await;
        assert!(!reply.status.is_success(), "GET: {}", reply.status);
    }
    assert_eq!(pins(&storage).await, ["view Pinned"]);
}

/// VL004-A2: hostile names of a pinned view, event and tag are text in the markup,
/// on every page with the pane.
#[tokio::test]
async fn hostile_pinned_names_are_escaped() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let name = "<img src=x onerror=alert(1)>\"'";
    let view = direct_view(&storage, &format!("{name}v"), 1).await;
    let event = direct_event(&storage, &format!("{name}e"), 2).await;
    let task = add(&storage, "row", None, None).await;
    let tag = insert_tag(&storage, &format!("{name}t")).await;
    link(&storage, task, &tag).await;
    let router = super::app(&storage);
    for entry in [
        format!("custom:{view}"),
        format!("event:{event}"),
        format!("tag:{tag}"),
    ] {
        set(&router, &token, &entry, true).await;
    }
    for path in ["/", "/settings", "/templates"] {
        let html = markup(&get(&router, &token, path).await);
        assert!(html.contains("<h2>Pinned Views</h2>"), "{path}");
        assert!(html.matches("&lt;img src=x").count() >= 3, "{path}");
        for t in tags(&html) {
            assert!(!t.contains("onerror"), "{path}: {t}");
        }
    }
}

/// VL004: a deleted pinned view or event leaves the pane and no pin behind.
#[tokio::test]
async fn deleting_a_pinned_view_or_event_removes_the_pin() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let view = direct_view(&storage, "Doomed view", 1).await;
    let event = direct_event(&storage, "Doomed event", 2).await;
    let router = super::app(&storage);
    set(&router, &token, &format!("custom:{view}"), true).await;
    set(&router, &token, &format!("event:{event}"), true).await;
    for (path, call) in [
        (DeleteView::PATH, format!("view={view}")),
        (DeleteEvent::PATH, format!("event={event}")),
    ] {
        let reply = send(&router, api(path, call, &token)).await;
        assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    }
    assert!(pins(&storage).await.is_empty());
    let html = markup(&get(&router, &token, "/").await);
    assert!(!html.contains("Doomed") && !html.contains("Pinned Views"));
}

/// Pins the tag `name`.
async fn pin_tag(storage: &Storage, name: &str) {
    let tag = View::Tag(tag_handle(storage, name).await);
    change(storage, move |book| {
        book.set_pinned(&tag, true, clock::now()).unwrap();
    })
    .await;
}

/// VL004: a pinned tag goes with its last task; undoing the deletion brings it back
/// pinned, in its old place.
#[tokio::test]
async fn undo_brings_a_pinned_tag_back_in_its_place() {
    let storage = Storage::in_memory();
    let task = tagged(&storage, "doomed", &["one", "top/sub"]).await;
    tagged(&storage, "kept", &["two"]).await;
    for name in ["top/sub", "two", "one"] {
        pin_tag(&storage, name).await;
    }
    let undo = delete_task(&storage, &task).await;
    assert_eq!(pins(&storage).await, ["tag two"]);
    undo_delete_task(&storage, &undo).await;
    assert_eq!(pins(&storage).await, ["tag top/sub", "tag two", "tag one"]);
}

/// VL004: the same for a pinned main tag that only a sub tag of the deleted task
/// kept alive (the task itself has no link to the main tag).
#[tokio::test]
async fn undo_brings_a_pinned_parent_tag_back() {
    let storage = Storage::in_memory();
    let task = tagged(&storage, "doomed", &["top/sub"]).await;
    pin_tag(&storage, "top").await;
    let undo = delete_task(&storage, &task).await;
    assert!(pins(&storage).await.is_empty());
    undo_delete_task(&storage, &undo).await;
    assert_eq!(pins(&storage).await, ["tag top"]);
}
