//! Tests for tags (TA001). HTTP-level checks (session, Origin, status codes) are in
//! `http/tags.rs`. Expected values are the rules of `design/tags.md` and the
//! checks listed in `user-stories/TA001-Add-Tags.md`.

use super::{
    NOW, UNKNOWN, add, app,
    app::{add_task_tag, create_view, remove_task_tag, search_tags, update_title},
    bounded, complete_at, count, create, create_tagged, insert_tag, link, link_count, names_on,
    seed, tag_count, tag_handle, tag_names,
};
use crate::auth::tests::data::{change, edit_tasks, remove_rows, remove_tasks};
use crate::clock::{self, MINUTE};
use crate::tasks::{
    book::{new_handle, records::Tag},
    tags::name_key,
};
use crate::{
    storage::file::Storage,
    tasks::{book::create::NewTask, custom_views::ViewForm, error::TaskError},
};

/// The codes of results, `"ok"` for success.
fn code<T>(r: &Result<T, TaskError>) -> String {
    r.as_ref()
        .map_or_else(|e| e.code().to_owned(), |_| "ok".to_owned())
}

/// Inserts `n` tags named `{prefix}{i}` created an hour ago (outside the rate
/// window).
pub(super) async fn seed_tags(storage: &Storage, n: i64, prefix: &str) {
    let hour_ago = clock::now() - 60 * MINUTE;
    let names: Vec<String> = (1..=n).map(|i| format!("{prefix}{i}")).collect();
    change(storage, move |book| {
        for name in names {
            let tag = Tag {
                name,
                created_at: hour_ago,
                pinned_at: None,
            };
            book.tags.insert(&new_handle("test", "").unwrap(), tag);
        }
    })
    .await;
}

/// Deletes all tasks, links and tags, to start a new scenario in one test.
async fn clear(storage: &Storage) {
    remove_tasks(storage).await;
    remove_rows(storage, |book| &mut book.tags, |_| true).await;
}

/// Counts of (tasks, tags, links), to prove "nothing written".
async fn totals(storage: &Storage) -> (usize, usize, usize) {
    let (tasks, tags) = (count(storage).await, tag_count(storage).await);
    (tasks, tags, link_count(storage).await)
}

/// TA001: `#Work` creates one tag with display name `Work`; a later `#work` and
/// `#WORK` reuse it and keep the display name; the stored title has no token.
#[tokio::test]
async fn hash_word_creates_one_tag_that_later_spellings_reuse() {
    let storage = Storage::in_memory();
    let id1 = create_tagged(&storage, "first #Work", "", None)
        .await
        .unwrap();
    assert_eq!(tag_names(&storage).await, ["Work"]);
    let h1 = id1;
    assert_eq!(super::snapshot(&storage, &h1).await.title, "first");
    let id2 = create_tagged(&storage, "second #work", "", None)
        .await
        .unwrap();
    let id3 = create_tagged(&storage, "third #WORK #Work", "", None)
        .await
        .unwrap();
    assert_eq!(tag_names(&storage).await, ["Work"]);
    assert_eq!(names_on(&storage, &h1).await, ["Work"]);
    assert_eq!(names_on(&storage, &id2).await, ["Work"]);
    assert_eq!(names_on(&storage, &id3).await, ["Work"]);
    let links = link_count(&storage).await;
    assert_eq!(links, 3, "the same tag twice in a title is one link");
    // The first spelling wins when the first use is lowercase.
    create_tagged(&storage, "x #zed #ZED", "", None)
        .await
        .unwrap();
    assert_eq!(tag_names(&storage).await, ["Work", "zed"]);
}

/// TA001: `tags` handles and `#word` tokens both attach; a handle and the same
/// tag as a token make one link.
#[tokio::test]
async fn handles_and_tokens_attach_together() {
    let storage = Storage::in_memory();
    let work = insert_tag(&storage, "Work").await;
    let id = create_tagged(&storage, "x #work #home", &work, None)
        .await
        .unwrap();
    let h = id;
    assert_eq!(names_on(&storage, &h).await, ["Work", "home"]);
    // `#work` of a later task is the same tag.
    create_tagged(&storage, "y #work", "", None).await.unwrap();
    assert_eq!(tag_names(&storage).await, ["Work", "home"]);
}

/// TA001-A5: 30 concurrent creates with `#Work`, `#work` and `#WORK` end with one
/// tag and no server error (the task rate limit lets exactly 20 through).
#[tokio::test]
async fn concurrent_creates_with_differently_cased_tags_make_one_tag() {
    let storage = Storage::in_memory();
    let results = bounded(async {
        let mut joins = Vec::new();
        for i in 0..30 {
            let storage = storage.clone();
            joins.push(tokio::spawn(async move {
                let tag = ["Work", "work", "WORK"][i % 3];
                create_tagged(&storage, &format!("t{i} #{tag}"), "", None).await
            }));
        }
        let mut out = Vec::new();
        for j in joins {
            out.push(j.await.unwrap());
        }
        out
    })
    .await;
    for r in &results {
        assert!(
            matches!(code(r).as_str(), "ok" | "task_rate"),
            "unexpected {}",
            code(r)
        );
    }
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 20);
    assert_eq!(tag_count(&storage).await, 1);
    assert_eq!(link_count(&storage).await, 20);
}

/// TA001-A5: 30 concurrent title saves (no task rate limit) with different cases
/// of one tag, and 10 concurrent `add_task_tag` calls, end with one tag.
#[tokio::test]
async fn concurrent_title_saves_and_tag_adds_make_one_tag() {
    let storage = Storage::in_memory();
    let mut handles = Vec::new();
    for i in 0..40 {
        handles.push(add(&storage, &format!("task {i}"), None, None).await);
    }
    let results = bounded(async {
        let mut joins = Vec::new();
        for (i, h) in handles.iter().enumerate().take(30) {
            let (storage, h) = (storage.clone(), h.clone());
            joins.push(tokio::spawn(async move {
                let tag = ["Work", "work", "WORK"][i % 3];
                update_title(&storage, &h, &format!("renamed {i} #{tag}"), None)
                    .await
                    .map(|_| ())
            }));
        }
        for (i, h) in handles.iter().enumerate().skip(30) {
            let (storage, h) = (storage.clone(), h.clone());
            joins.push(tokio::spawn(async move {
                let name = ["wOrK", "WoRk", "work", "WORK", "Work"][i % 5];
                add_task_tag(&storage, &h, name, None).await.map(|_| ())
            }));
        }
        let mut out = Vec::new();
        for j in joins {
            out.push(j.await.unwrap());
        }
        out
    })
    .await;
    for r in &results {
        assert_eq!(code(r), "ok");
    }
    assert_eq!(tag_names(&storage).await.len(), 1);
    assert_eq!(link_count(&storage).await, 40);
}

/// TA001-A5: `#İstanbul` and `#istanbul` follow the lowercase rule (`to_lowercase`
/// is not one-to-one): concurrent use gives no server error, every task has
/// exactly one of them, and the tags in the table have distinct keys.
#[tokio::test]
async fn unicode_lowercase_is_consistent_under_concurrency() {
    let storage = Storage::in_memory();
    let mut handles = Vec::new();
    for i in 0..20 {
        handles.push(add(&storage, &format!("task {i}"), None, None).await);
    }
    let results = bounded(async {
        let mut joins = Vec::new();
        for (i, h) in handles.iter().enumerate() {
            let (storage, h) = (storage.clone(), h.clone());
            joins.push(tokio::spawn(async move {
                let tag = ["\u{0130}stanbul", "istanbul", "\u{0130}STANBUL", "ISTANBUL"][i % 4];
                update_title(&storage, &h, &format!("trip {i} #{tag}"), None)
                    .await
                    .map(|_| ())
            }));
        }
        let mut out = Vec::new();
        for j in joins {
            out.push(j.await.unwrap());
        }
        out
    })
    .await;
    for r in &results {
        assert_eq!(code(r), "ok");
    }
    let names = tag_names(&storage).await;
    let keys: Vec<String> = names.iter().map(|name| name_key(name)).collect();
    let mut distinct = keys.clone();
    distinct.sort();
    distinct.dedup();
    assert_eq!(keys.len(), distinct.len());
    // `to_lowercase` maps U+0130 to "i" plus a combining dot, so the two spellings
    // are two tags, each spelling of one of them reuses it.
    assert_eq!(keys.len(), 2, "{keys:?}");
    assert_eq!(link_count(&storage).await, 20);
}

/// TA001: the 11th tag on a task is `tag_count` (by name, and through a title);
/// the task keeps its 10 tags and nothing is written.
#[tokio::test]
async fn eleventh_tag_on_a_task_is_tag_count() {
    let storage = Storage::in_memory();
    let h = add(&storage, "limits", None, None).await;
    for i in 1..=10 {
        add_task_tag(&storage, &h, &format!("t{i}"), Some(NOW))
            .await
            .unwrap();
    }
    let before = totals(&storage).await;
    let err = add_task_tag(&storage, &h, "t11", Some(NOW))
        .await
        .unwrap_err();
    assert_eq!(err.code(), "tag_count");
    assert_eq!(totals(&storage).await, before);
    // An existing tag the task has already is not an error at the limit.
    let tags = add_task_tag(&storage, &h, "T5", Some(NOW)).await.unwrap();
    assert_eq!(tags.len(), 10);
    // Through the title as well.
    let err = update_title(&storage, &h, "x #t12", Some(NOW))
        .await
        .unwrap_err();
    assert_eq!(err.code(), "tag_count");
    assert_eq!(totals(&storage).await, before);
}

/// TA001: with 100 tags on the instance a new tag is `tag_limit` (by name and in a
/// create), nothing is written, and reusing an existing tag still works.
#[tokio::test]
async fn hundred_and_first_tag_is_tag_limit() {
    let storage = Storage::in_memory();
    let h = add(&storage, "task", None, None).await;
    seed_tags(&storage, 100, "old").await;
    let before = totals(&storage).await;
    let err = add_task_tag(&storage, &h, "fresh", None).await.unwrap_err();
    assert_eq!(err.code(), "tag_limit");
    let err = create_tagged(&storage, "new #fresh", "", None)
        .await
        .unwrap_err();
    assert_eq!(err.code(), "tag_limit");
    assert_eq!(totals(&storage).await, before);
    // Reusing an existing tag is fine at the limit.
    add_task_tag(&storage, &h, "OLD7", None).await.unwrap();
}

/// TA001: the 21st new tag within a minute is `tag_rate` (by name and through a
/// title), nothing is written, and after the window it works again.
#[tokio::test]
async fn twenty_first_new_tag_in_a_minute_is_tag_rate() {
    let storage = Storage::in_memory();
    let mut tasks = Vec::new();
    for i in 0..3 {
        tasks.push(add(&storage, &format!("task {i}"), None, None).await);
    }
    for i in 0..20 {
        add_task_tag(&storage, &tasks[i / 10], &format!("r{i}"), Some(NOW))
            .await
            .unwrap();
    }
    let before = totals(&storage).await;
    let err = add_task_tag(&storage, &tasks[2], "r20", Some(NOW))
        .await
        .unwrap_err();
    assert_eq!(err.code(), "tag_rate");
    let err = update_title(&storage, &tasks[2], "x #r21", Some(NOW + 30))
        .await
        .unwrap_err();
    assert_eq!(err.code(), "tag_rate");
    assert_eq!(totals(&storage).await, before);
    // Outside the window it works again.
    add_task_tag(&storage, &tasks[2], "r20", Some(NOW + 61))
        .await
        .unwrap();
}

/// TA001-A6: 30 concurrent creations of new tags at 99 tags end with exactly 100
/// (through titles that are not task-rate limited, and through creates).
#[tokio::test]
async fn concurrent_new_tags_at_99_end_with_exactly_100() {
    let storage = Storage::in_memory();
    seed_tags(&storage, 99, "old").await;
    let mut handles = Vec::new();
    for i in 0..30 {
        handles.push(add(&storage, &format!("task {i}"), None, None).await);
    }
    let results = bounded(async {
        let mut joins = Vec::new();
        for (i, h) in handles.iter().enumerate() {
            let (storage, h) = (storage.clone(), h.clone());
            joins.push(tokio::spawn(async move {
                update_title(&storage, &h, &format!("t{i} #new{i}"), None)
                    .await
                    .map(|_| ())
            }));
        }
        let mut out = Vec::new();
        for j in joins {
            out.push(j.await.unwrap());
        }
        out
    })
    .await;
    for r in &results {
        assert!(
            matches!(code(r).as_str(), "ok" | "tag_limit"),
            "{}",
            code(r)
        );
    }
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    assert_eq!(tag_count(&storage).await, 100);

    // The same through create_task's path (task rate allows 20 of the 30), from
    // 99 tags again and with the earlier tasks out of the rate window.
    super::backdate(&storage).await;
    edit_tasks(&storage, |task| task.tags.clear()).await;
    remove_rows(&storage, |book| &mut book.tags, |_| true).await;
    seed_tags(&storage, 99, "old").await;
    let results = bounded(async {
        let mut joins = Vec::new();
        for i in 0..30 {
            let storage = storage.clone();
            joins.push(tokio::spawn(async move {
                create_tagged(&storage, &format!("c{i} #new{i}"), "", None)
                    .await
                    .map(|_| ())
            }));
        }
        let mut out = Vec::new();
        for j in joins {
            out.push(j.await.unwrap());
        }
        out
    })
    .await;
    for r in &results {
        assert!(
            matches!(code(r).as_str(), "ok" | "tag_limit" | "task_rate"),
            "{}",
            code(r)
        );
    }
    assert_eq!(tag_count(&storage).await, 100);
}

/// TA001-A11: a create that fails leaves no task, no tag and no link: a title of
/// only tags, an invalid date, more than 10 tags, `task_total`, `task_limit`,
/// `task_rate` and `tag_limit`.
#[tokio::test]
async fn a_failed_create_writes_nothing() {
    let storage = Storage::in_memory();
    let new = |title: &'static str, due: &'static str| NewTask {
        title,
        due,
        start: "",
        tags: "",
        recur: Default::default(),
        remind: "",
    };
    let before = totals(&storage).await;
    for (n, want) in [
        (new("#fresh", ""), "title_empty"),
        (
            new("#a1 #a2 #a3 #a4 #a5 #a6 #a7 #a8 #a9 #a10", ""),
            "title_empty",
        ),
        (new("x #fresh", "2026-02-30"), "date_invalid"),
        (new("x #fresh", "2101-01-01"), "date_range"),
        (
            new("x #a1 #a2 #a3 #a4 #a5 #a6 #a7 #a8 #a9 #a10 #a11", ""),
            "tag_count",
        ),
        (new("x #fresh\u{200B}", ""), "title_chars"),
    ] {
        let err = app::create(&storage, &n, None).await.unwrap_err();
        assert_eq!(err.code(), want, "{n:?}");
    }
    let start_after_due = NewTask {
        title: "x #fresh",
        due: "2026-11-01",
        start: "2026-11-02",
        tags: "",
        recur: Default::default(),
        remind: "",
    };
    let err = app::create(&storage, &start_after_due, None)
        .await
        .unwrap_err();
    assert_eq!(err.code(), "date_order");
    assert_eq!(totals(&storage).await, before);

    // task_total: 2000 tasks exist.
    seed(&storage, 2000, "old").await;
    let before = totals(&storage).await;
    let err = create_tagged(&storage, "x #fresh", "", None)
        .await
        .unwrap_err();
    assert_eq!(err.code(), "task_total");
    assert_eq!(totals(&storage).await, before);

    // task_limit: 500 active tasks exist.
    clear(&storage).await;
    seed(&storage, 500, "old").await;
    let before = totals(&storage).await;
    let err = create_tagged(&storage, "x #fresh", "", None)
        .await
        .unwrap_err();
    assert_eq!(err.code(), "task_limit");
    assert_eq!(totals(&storage).await, before);

    // task_rate: 20 tasks in the last minute.
    clear(&storage).await;
    for i in 0..20 {
        create(&storage, &format!("t{i}"), "", "", Some(NOW))
            .await
            .unwrap();
    }
    let before = totals(&storage).await;
    let err = create_tagged(&storage, "x #fresh", "", Some(NOW))
        .await
        .unwrap_err();
    assert_eq!(err.code(), "task_rate");
    assert_eq!(totals(&storage).await, before);

    // tag_limit: 100 tags exist.
    clear(&storage).await;
    seed_tags(&storage, 100, "old").await;
    let before = totals(&storage).await;
    let err = create_tagged(&storage, "x #fresh", "", None)
        .await
        .unwrap_err();
    assert_eq!(err.code(), "tag_limit");
    assert_eq!(totals(&storage).await, before);
}

/// TA001-A11: a failing title edit (invalid, or over a limit) creates no tag.
#[tokio::test]
async fn a_failed_title_edit_creates_no_tag() {
    let storage = Storage::in_memory();
    let h = add(&storage, "keep", None, None).await;
    for raw in [
        "#only",
        "x #fresh\u{202E}",
        "x #fresh\nz",
        &format!("x #{}", "a".repeat(31)),
    ] {
        assert!(
            update_title(&storage, &h, raw, None).await.is_err(),
            "{raw:?}"
        );
    }
    assert_eq!(tag_count(&storage).await, 0);
}

/// TA001: removing the last link of a tag with no view deletes the tag; a tag
/// used by a custom view stays; a tag with another task stays; a tag that only
/// has a completed task stays.
#[tokio::test]
async fn orphan_tags_are_deleted_but_used_tags_stay() {
    let storage = Storage::in_memory();
    let h1 = add(&storage, "one", None, None).await;
    let h2 = add(&storage, "two", None, None).await;
    for name in ["solo", "shared", "viewed"] {
        add_task_tag(&storage, &h1, name, None).await.unwrap();
    }
    add_task_tag(&storage, &h2, "shared", None).await.unwrap();
    let (solo, shared, viewed) = (
        tag_handle(&storage, "solo").await,
        tag_handle(&storage, "shared").await,
        tag_handle(&storage, "viewed").await,
    );
    let form = ViewForm {
        name: "uses viewed",
        match_mode: "all",
        tags: &viewed,
        start_from: "",
        start_to: "",
        due_from: "",
        due_to: "",
        window_basis: "",
        window_days: "",
    };
    create_view(&storage, &form, None).await.unwrap();
    for tag in [&solo, &shared, &viewed] {
        remove_task_tag(&storage, &h1, tag).await.unwrap();
    }
    assert_eq!(tag_names(&storage).await, ["shared", "viewed"]);
    // The last task link of `shared` goes: it is deleted now.
    remove_task_tag(&storage, &h2, &shared).await.unwrap();
    assert_eq!(tag_names(&storage).await, ["viewed"]);
    // A tag whose only task is completed stays when it keeps the link.
    let h3 = add(&storage, "three", None, None).await;
    add_task_tag(&storage, &h3, "done-tag", None).await.unwrap();
    complete_at(&storage, &h3, "2026-11-08 08:00+00").await;
    assert_eq!(tag_names(&storage).await, ["done-tag", "viewed"]);
    // Removing it from the completed task (the last link) deletes it.
    let done = tag_handle(&storage, "done-tag").await;
    remove_task_tag(&storage, &h3, &done).await.unwrap();
    assert_eq!(tag_names(&storage).await, ["viewed"]);
}

/// TA001 unknown tag handle: a valid UUID that no tag has, sent in `create_task`'s
/// `tags` and in `remove_task_tag`, is `tag_gone`, nothing is written, and the
/// result equals that for a malformed value; numbers and malformed
/// values are `tag_gone` too.
#[tokio::test]
async fn unknown_tag_handles_are_tag_gone_like_malformed_ones() {
    let storage = Storage::in_memory();
    let tag_id = insert_tag(&storage, "Real").await;
    let task_handle = add(&storage, "task", None, None).await;
    link(&storage, &task_handle, &tag_id).await;
    let real_tag = insert_tag(&storage, "Mine").await;
    let before = totals(&storage).await;
    let tasks_before = count(&storage).await;

    let unknown = create_tagged(&storage, "x", UNKNOWN, None).await;
    let malformed = create_tagged(&storage, "x", "not-a-handle", None).await;
    assert_eq!(code(&unknown), "tag_gone");
    assert_eq!(
        unknown.unwrap_err().to_string(),
        malformed.unwrap_err().to_string()
    );
    // One unknown handle spoils the whole call, also next to an existing tag.
    let mixed = create_tagged(&storage, "x", &format!("{real_tag} {UNKNOWN}"), None).await;
    assert_eq!(code(&mixed), "tag_gone");
    // `tag=1` and malformed values.
    let bad = [
        "1".to_owned(),
        String::new() + "x",
        "'; DROP TABLE tags;--".to_owned(),
        format!("{{{real_tag}}}"),
        format!("{real_tag}\0"),
    ];
    for raw in &bad {
        assert_eq!(
            code(&create_tagged(&storage, "x", raw, None).await),
            "tag_gone",
            "{raw:?}"
        );
        let removal = remove_task_tag(&storage, &task_handle, raw).await;
        assert_eq!(code(&removal), "tag_gone", "{raw:?}");
    }
    let unknown = remove_task_tag(&storage, &task_handle, UNKNOWN)
        .await
        .unwrap_err();
    let malformed = remove_task_tag(&storage, &task_handle, "x")
        .await
        .unwrap_err();
    assert_eq!(unknown.code(), "tag_gone");
    assert_eq!(unknown.to_string(), malformed.to_string());
    assert_eq!(totals(&storage).await, before);
    assert_eq!(count(&storage).await, tasks_before);
    assert_eq!(tag_names(&storage).await, ["Mine", "Real"]);
}

/// TA001 unknown &task_handle handle: `add_task_tag` and `remove_task_tag` with a valid UUID
/// that no &task_handle has are `task_gone`, no link changes, no tag is created, and the
/// result equals that for a malformed value.
#[tokio::test]
async fn unknown_task_handles_are_task_gone_like_malformed_ones() {
    let storage = Storage::in_memory();
    let h = add(&storage, "task", None, None).await;
    add_task_tag(&storage, &h, "keep", None).await.unwrap();
    let keep = tag_handle(&storage, "keep").await;
    let other_tag = insert_tag(&storage, "mine").await;
    let before = totals(&storage).await;
    for handle in [UNKNOWN, "1", "x", "", "'; DROP TABLE tasks;--"] {
        let add_result = add_task_tag(&storage, handle, "intruder", None).await;
        assert_eq!(code(&add_result), "task_gone", "{handle:?}");
        let remove_result = remove_task_tag(&storage, handle, &keep).await;
        assert_eq!(code(&remove_result), "task_gone", "{handle:?}");
        let own_tag = remove_task_tag(&storage, handle, &other_tag).await;
        assert_eq!(code(&own_tag), "task_gone", "{handle:?}");
    }
    let unknown = add_task_tag(&storage, UNKNOWN, "intruder", None)
        .await
        .unwrap_err();
    let malformed = add_task_tag(&storage, "x", "intruder", None)
        .await
        .unwrap_err();
    assert_eq!(unknown.to_string(), malformed.to_string());
    assert_eq!(totals(&storage).await, before);
    assert_eq!(names_on(&storage, &h).await, ["keep"]);
    assert_eq!(tag_names(&storage).await, ["keep", "mine"]);
}

/// TA001: adding a tag twice and removing an absent one are no-ops without error;
/// the result lists the task's tags sorted ignoring case.
#[tokio::test]
async fn repeated_adds_and_absent_removals_are_no_ops() {
    let storage = Storage::in_memory();
    let h1 = add(&storage, "one", None, None).await;
    let h2 = add(&storage, "two", None, None).await;
    add_task_tag(&storage, &h1, "Beta", None).await.unwrap();
    add_task_tag(&storage, &h1, "alpha", None).await.unwrap();
    let again = add_task_tag(&storage, &h1, "BETA", None).await.unwrap();
    let names: Vec<&str> = again.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["alpha", "Beta"]);
    assert_eq!(link_count(&storage).await, 2);
    // Removing a tag that task two does not have (it is on task one).
    let alpha = tag_handle(&storage, "alpha").await;
    let tags = remove_task_tag(&storage, &h2, &alpha).await.unwrap();
    assert!(tags.is_empty());
    assert_eq!(names_on(&storage, &h1).await, ["Beta", "alpha"]);
    assert_eq!(tag_names(&storage).await, ["Beta", "alpha"]);
    // Removing twice.
    remove_task_tag(&storage, &h1, &alpha).await.unwrap();
    assert_eq!(
        code(&remove_task_tag(&storage, &h1, &alpha).await),
        "tag_gone",
        "the tag is gone after its last link was removed"
    );
    // Hostile names are rejected without writing.
    let before = totals(&storage).await;
    for name in [
        "",
        "a b",
        "<script>alert(1)</script>",
        "\" onmouseover=x x=\"",
        "a.b",
        "#x",
        "\u{1F642}",
    ] {
        let r = add_task_tag(&storage, &h1, name, None).await;
        assert_eq!(code(&r), "tag_name", "{name:?}");
    }
    let r = add_task_tag(&storage, &h1, &"z".repeat(31), None).await;
    assert_eq!(code(&r), "tag_long");
    assert_eq!(totals(&storage).await, before);
}

/// TA001: adding or removing a tag never touches the task row (title, dates,
/// completion).
#[tokio::test]
async fn tag_changes_do_not_touch_the_task_row() {
    let storage = Storage::in_memory();
    let h = add(&storage, "t", Some("2026-11-20"), Some("2026-11-10")).await;
    complete_at(&storage, &h, "2026-11-08 08:00+00").await;
    let before = super::snapshot(&storage, &h).await;
    add_task_tag(&storage, &h, "x", None).await.unwrap();
    let x = tag_handle(&storage, "x").await;
    remove_task_tag(&storage, &h, &x).await.unwrap();
    assert_eq!(super::snapshot(&storage, &h).await, before);
}

/// TA001-A10: the search is a case-insensitive `starts_with`, at most 8, ordered;
/// `%`, `_`, `\`, SQL text, a 31-character prefix and a newline return nothing
/// special; `_` matches only a literal `_`; an empty prefix returns at most 8.
#[tokio::test]
async fn search_tags_is_a_literal_prefix_match() {
    let storage = Storage::in_memory();
    for name in ["Work", "work2", "Wonder", "home", "Zed", "axb"] {
        insert_tag(&storage, name).await;
    }
    let names = |tags: Vec<crate::tasks::api::TagView>| -> Vec<String> {
        tags.into_iter().map(|t| t.name).collect()
    };
    assert_eq!(
        names(search_tags(&storage, "wo").await.unwrap()),
        ["Wonder", "Work", "work2"]
    );
    assert_eq!(
        names(search_tags(&storage, "WO").await.unwrap()),
        ["Wonder", "Work", "work2"]
    );
    assert_eq!(
        names(search_tags(&storage, "work").await.unwrap()),
        ["Work", "work2"]
    );
    assert_eq!(
        names(search_tags(&storage, "work2").await.unwrap()),
        ["work2"]
    );
    assert!(search_tags(&storage, "nothing").await.unwrap().is_empty());
    // The returned id is the tag's handle.
    let found = search_tags(&storage, "home").await.unwrap();
    assert_eq!(found[0].id, tag_handle(&storage, "home").await);
    // Hostile prefixes return an empty list, without an error.
    let long = "a".repeat(31);
    for prefix in [
        "%",
        "_",
        "\\",
        "'; DROP TABLE tags;--",
        long.as_str(),
        "a\nb",
        "\n",
        "a b",
        "%%",
        "w%",
        "\u{0}",
    ] {
        let found = search_tags(&storage, prefix).await.unwrap();
        assert!(found.is_empty(), "{prefix:?} -> {found:?}");
    }
    let tags_left = tag_count(&storage).await;
    assert_eq!(tags_left, 6);
    // `_` is a legal tag character and matches only itself.
    insert_tag(&storage, "_under").await;
    assert_eq!(names(search_tags(&storage, "_").await.unwrap()), ["_under"]);
    assert!(search_tags(&storage, "a_b").await.unwrap().is_empty());
    // An empty prefix returns at most 8, ordered by name.
    clear(&storage).await;
    for i in 1..=12 {
        insert_tag(&storage, &format!("t{i:02}")).await;
    }
    let all = names(search_tags(&storage, "").await.unwrap());
    assert_eq!(
        all,
        ["t01", "t02", "t03", "t04", "t05", "t06", "t07", "t08"]
    );
    let t = names(search_tags(&storage, "t1").await.unwrap());
    assert_eq!(t, ["t10", "t11", "t12"]);
}

/// TA001-A9: titles made of hostile building blocks never give a server error
/// when saved (only documented codes); no title leaves a tag that is not valid.
#[tokio::test]
async fn fuzzed_titles_never_give_a_server_error() {
    let storage = Storage::in_memory();
    let h = add(&storage, "fuzz", None, None).await;
    let pieces = [
        "#",
        "##",
        " ",
        "\t",
        "\n",
        "\0",
        "a",
        "Work",
        "WORK",
        "x1",
        "_",
        "-",
        ".",
        "C#",
        "\u{200B}",
        "\u{202E}",
        "\u{FF37}",
        "\u{043E}",
        "\u{00DF}",
        "\u{0130}",
        "\u{1F642}",
        "\u{4ED5}",
        "<b>",
        "\"",
        "'",
        "%",
        "\\",
        ";",
        "#aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "#t1 #t2 #t3",
    ];
    let mut state = 0x2545_F491_4F6C_DD1Du64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    for _ in 0..300 {
        let n = (next() % 25) as usize;
        let raw: String = (0..n)
            .map(|_| pieces[(next() % pieces.len() as u64) as usize])
            .collect();
        let result = update_title(&storage, &h, &raw, None).await;
        assert_ne!(code(&result), "server", "{raw:?}");
        let result =
            create_tagged(&storage, &raw, "", Some(NOW + (next() % 1000) as i64 * 100)).await;
        assert_ne!(code(&result), "server", "{raw:?}");
    }
    let names = tag_names(&storage).await;
    for name in names {
        assert!((1..=30).contains(&name.chars().count()), "{name:?}");
        assert!(
            name.chars().all(crate::tasks::tags::is_tag_char),
            "{name:?}"
        );
    }
}

/// TA001: 10 tag handles are accepted for a create; ten handles plus one more tag
/// as a token are eleven tags on the task: `tag_count`, nothing written.
#[tokio::test]
async fn ten_prefilled_tag_handles_are_the_most() {
    let storage = Storage::in_memory();
    let mut handles = Vec::new();
    for i in 0..11 {
        handles.push(insert_tag(&storage, &format!("t{i}")).await);
    }
    let ten = handles[..10].join(" ");
    let id = create_tagged(&storage, "ten tags", &ten, None)
        .await
        .unwrap();
    assert_eq!(names_on(&storage, &id).await.len(), 10);
    let before = totals(&storage).await;
    let err = create_tagged(&storage, "x #extra", &ten, None)
        .await
        .unwrap_err();
    assert_eq!(err.code(), "tag_count");
    assert_eq!(totals(&storage).await, before);
}

/// TA001 (tags.md "Errors": `tag_count` is "over 10 on a task or in a title"): 11
/// tag handles in `create_task`'s `tags` are `tag_count`, with nothing written.
#[tokio::test]
async fn eleven_prefilled_tag_handles_is_tag_count() {
    let storage = Storage::in_memory();
    let mut handles = Vec::new();
    for i in 0..11 {
        handles.push(insert_tag(&storage, &format!("t{i}")).await);
    }
    let before = totals(&storage).await;
    let err = create_tagged(&storage, "eleven tags", &handles.join(" "), None)
        .await
        .unwrap_err();
    assert_eq!(err.code(), "tag_count");
    assert_eq!(totals(&storage).await, before);
}
