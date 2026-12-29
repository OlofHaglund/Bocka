//! HTTP tests for renaming and deleting tags (TA004): `get_tag_usage`, `rename_tag` and
//! `delete_tag` through the real router (session, Origin, status codes, headers), and the
//! pages afterwards. The rules and races are in `../edit_tags.rs`. "Rename" and "Delete"
//! in the context menu and the dialogs exist only in the browser (`scripts/browser-test.py`).

use crate::auth::tests::data::{NOW, UNKNOWN, create_view, tag_handle, view_form};
use crate::storage::file::Storage;
use axum::http::{StatusCode, header};
use leptos::server_fn::ServerFn;

use super::{
    BAD_ORIGINS, Call, api,
    delete::{direct_event, direct_view},
    enc, invalid_cookies, login,
    pages::{markup, tags},
    send,
    sub_tags::{pane, tagged},
    world,
};
use crate::tasks::{
    custom_views::ViewForm,
    tag_api::{DeleteTag, GetTagUsage, RenameTag, TagUsage},
};

/// The body of `rename_tag`.
fn rename(tag: &str, name: &str) -> String {
    format!("tag={}&name={}", enc(tag), enc(name))
}

/// The body of `delete_tag`.
fn delete(tag: &str, confirmed: &str) -> String {
    format!("tag={}&confirmed={}", enc(tag), enc(confirmed))
}

/// A view whose only condition is the tag; returns its handle.
async fn view_of(storage: &Storage, name: &str, tags: &str) -> String {
    let form = ViewForm {
        tags,
        ..view_form(name)
    };
    create_view(storage, &form, NOW).await
}

/// TA004: the three functions answer with JSON that is `private, no-store`; reading needs
/// no `Origin`; the pages show the new name, and after the delete neither tag nor view.
#[tokio::test]
async fn a_tag_is_read_renamed_and_deleted() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    tagged(&storage, "ROW", &["oldname/sub"]).await;
    let tag = tag_handle(&storage, "oldname").await;
    let sub = tag_handle(&storage, "oldname/sub").await;
    let view = view_of(&storage, "ONLYTAG", &tag).await;
    let router = super::app(&storage);

    let mut read = api(GetTagUsage::PATH, format!("tag={tag}"), &token);
    read.origin = None;
    let r = send(&router, read).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.headers[header::CONTENT_TYPE], "application/json");
    assert_eq!(r.headers[header::CACHE_CONTROL], "private, no-store");
    let usage: TagUsage = serde_json::from_str(&r.body).unwrap();
    assert_eq!((usage.name.as_str(), usage.tasks), ("oldname", 1));
    assert_eq!(usage.sub_tags[0].id, sub);
    assert_eq!(usage.deleted[0].id, view);

    let call = api(RenameTag::PATH, rename(&tag, "newname"), &token);
    let r = send(&router, call).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.headers[header::CACHE_CONTROL], "private, no-store");
    let path = format!("/?view=tag:{tag}");
    let page = send(&router, Call::get(&path).session(&token)).await;
    let html = markup(&page.body);
    assert!(pane(&html).contains("newname") && html.contains("newname/sub"));
    assert!(!page.body.contains("oldname"));

    let r = send(&router, api(DeleteTag::PATH, delete(&tag, ""), &token)).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert_eq!(r.body, "ServerError|tag_confirm");
    let confirmed = format!("{sub} {view}");
    let call = api(DeleteTag::PATH, delete(&tag, &confirmed), &token);
    let r = send(&router, call).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.headers[header::CACHE_CONTROL], "private, no-store");
    let mut gone: Vec<String> = serde_json::from_str(&r.body).unwrap();
    let mut want = vec![tag, sub];
    gone.sort();
    want.sort();
    assert_eq!(gone, want);
    let page = send(&router, Call::get("/?view=all").session(&token)).await;
    assert!(page.body.contains("ROW"));
    assert!(!page.body.contains("newname") && !page.body.contains("ONLYTAG"));
    // The view of the deleted tag falls back to Today.
    let page = send(&router, Call::get(&path).session(&token)).await;
    assert_eq!(page.status, StatusCode::OK);
}

/// TA004-A1: both writers refuse a foreign, `null` or missing `Origin` with 403, and a GET
/// is no call; nothing is changed.
#[tokio::test]
async fn a_bad_origin_changes_nothing() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    tagged(&storage, "row", &["work"]).await;
    let tag = tag_handle(&storage, "work").await;
    let before = world(&storage).await;
    let router = super::app(&storage);
    for (path, body) in [
        (RenameTag::PATH, rename(&tag, "job")),
        (DeleteTag::PATH, delete(&tag, "")),
    ] {
        for origin in BAD_ORIGINS {
            let call = api(path, body.clone(), &token).origin(origin);
            let r = send(&router, call).await;
            assert_eq!(r.status, StatusCode::FORBIDDEN, "{path} {origin:?}");
            assert_eq!(r.body, "ServerError|origin", "{path} {origin:?}");
        }
        let get = format!("{path}?{body}");
        let r = send(&router, Call::get(&get).session(&token)).await;
        assert!(!r.status.is_success(), "GET {path}: {}", r.status);
    }
    assert_eq!(world(&storage).await, before);
}

/// TA004-A1: without a valid session all three functions answer 401 with only the code:
/// nothing is returned or changed.
#[tokio::test]
async fn without_a_session_nothing_is_read_or_changed() {
    let storage = Storage::in_memory();
    tagged(&storage, "row", &["TOPSECRET"]).await;
    let tag = tag_handle(&storage, "TOPSECRET").await;
    let before = world(&storage).await;
    let router = super::app(&storage);
    for cookie in invalid_cookies(&storage).await {
        for (path, body) in [
            (GetTagUsage::PATH, format!("tag={tag}")),
            (RenameTag::PATH, rename(&tag, "job")),
            (DeleteTag::PATH, delete(&tag, "")),
        ] {
            let mut call = Call::post(path, body).json();
            if let Some(c) = &cookie {
                call = call.cookie(c.clone());
            }
            let r = send(&router, call).await;
            assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{path} {cookie:?}");
            assert_eq!(r.body, "ServerError|unauthenticated", "{path} {cookie:?}");
        }
    }
    assert_eq!(world(&storage).await, before);
}

/// TA004-A4: the hostile name of a view that uses the tag is returned as JSON data, and
/// the page of the tag has it only as escaped text.
#[tokio::test]
async fn a_hostile_name_is_data() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    tagged(&storage, "row", &["work"]).await;
    let tag = tag_handle(&storage, "work").await;
    let name = "<img src=x onerror=alert(1)>";
    view_of(&storage, name, &tag).await;
    let router = super::app(&storage);
    let r = send(
        &router,
        api(GetTagUsage::PATH, format!("tag={tag}"), &token),
    )
    .await;
    assert_eq!(r.headers[header::CONTENT_TYPE], "application/json");
    let usage: TagUsage = serde_json::from_str(&r.body).unwrap();
    assert_eq!(usage.deleted[0].name, name);
    let path = format!("/?view=tag:{tag}");
    let page = send(&router, Call::get(&path).session(&token)).await;
    let html = markup(&page.body);
    assert!(html.contains("&lt;img src=x"));
    for t in tags(&html) {
        assert!(!t.contains("onerror"), "{t}");
    }
}

/// TA004-A3: refusals are 400 or 404 with only the code and change nothing; what is not a
/// tag is 404 `tag_gone` for all three functions.
#[tokio::test]
async fn refusals_carry_only_a_code() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let row = tagged(&storage, "row", &["work/mail", "home"]).await;
    let tag = tag_handle(&storage, "work").await;
    let view = direct_view(&storage, "V", 1).await;
    let event = direct_event(&storage, "E", 2).await;
    let before = world(&storage).await;
    let router = super::app(&storage);
    for (name, code) in [
        ("", "tag_name"),
        ("a/b", "tag_name"),
        ("<script>", "tag_name"),
        (&"n".repeat(31), "tag_long"),
        (&"n".repeat(5000), "tag_long"),
        ("HOME", "tag_taken"),
    ] {
        let r = send(&router, api(RenameTag::PATH, rename(&tag, name), &token)).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{code}: {}", r.body);
        assert_eq!(r.body, format!("ServerError|{code}"));
    }
    for handle in [&view, &event, &row, UNKNOWN, "", "today", "x' OR 1=1 --"] {
        for (path, body) in [
            (GetTagUsage::PATH, format!("tag={}", enc(handle))),
            (RenameTag::PATH, rename(handle, "job")),
            (DeleteTag::PATH, delete(handle, "")),
        ] {
            let r = send(&router, api(path, body, &token)).await;
            assert_eq!(
                (r.status, r.body.as_str()),
                (StatusCode::NOT_FOUND, "ServerError|tag_gone"),
                "{path} {handle}"
            );
        }
    }
    assert_eq!(world(&storage).await, before);
}
